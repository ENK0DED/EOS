//! Replays the golden cases of the time windows of `akkudoktoreos.config.configabc`
//! (`parity/targets/timewindow.py`).
//!
//! The recorder passes windows as the descriptors of their fields and date-times,
//! durations and zones as the descriptors of `parity/targets/datetimeutil.py`; this file
//! builds the Rust values from them, calls the port in the context of the call (pendulum's
//! local zone, the frozen clock, the bundled zone data) and encodes the result as the
//! recorder did. A window of a result is its index in the recorded list.

use std::collections::BTreeMap;

use eos_numeric::NdArray;
use eos_parity::{Array, Call, Case, Error, Map, Mismatch, Report, Value};
use eos_time::calendar::{EPOCH_ORDINAL, ymd_to_ordinal};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass};
use eos_time::datetimeutil::Input;
use eos_time::duration::{self, DurClass, Duration, IntervalEnd};
use eos_time::error::{PyError, PyResult};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, Tz, ZoneClass};
use eos_time::tzdb::TzSource;
use eos_timewindow::configabc::{
    self as cfg, AsWindow, C_DAY_NAMES, Cycle, CycleTimeWindowSequence, DayOfWeek, Failure,
    TimeWindow, TimeWindowInit, TimeWindowSequence, ValueTimeWindow, ValueTimeWindowSequence,
};
use eos_timewindow::{Error as TwError, babel};

type Outcome = Result<Value, TwError>;

// ---------------------------------------------------------------- decoding

fn err(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

fn py(e: PyError) -> Error {
    err(format!("decoding raised {}: {e}", e.kind.name()))
}

fn num(value: &Value) -> Result<Num, Error> {
    match value {
        Value::Int(i) => Ok(Num::Int(*i)),
        Value::Float(f) => Ok(Num::Float(*f)),
        Value::Bool(b) => Ok(Num::Int(i64::from(*b))),
        other => Err(err(format!("not a number: {}", other.describe()))),
    }
}

fn opt<'a>(map: &'a Map, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

fn decode_tz(desc: &Value) -> Result<Option<Tz>, Error> {
    if desc.is_null() {
        return Ok(None);
    }
    let tz = match desc.get("type")?.as_str()? {
        "Timezone" => tz::zone(desc.get("key")?.as_str()?, ZoneClass::Pendulum).map_err(py)?,
        "ZoneInfo" => tz::zone(desc.get("key")?.as_str()?, ZoneClass::Stdlib).map_err(py)?,
        "timezone" => {
            let map = desc.as_map()?;
            let offset = TimeDelta::from_microseconds(i128::from(desc.get("offset_us")?.as_i64()?))
                .map_err(py)?;
            let name = opt(map, "name")
                .map(|v| v.as_str().map(str::to_owned))
                .transpose()?;
            tz::std_timezone(offset, name)
        }
        other => return Err(err(format!("unknown zone {other}"))),
    };
    Ok(Some(tz))
}

fn fields(value: &Value, n: usize) -> Result<Vec<i64>, Error> {
    let mut out: Vec<i64> = value
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    out.resize(n.max(out.len()), 0);
    Ok(out)
}

fn decode(desc: &Value) -> Result<Input, Error> {
    Ok(match desc {
        Value::Null => Input::None,
        Value::Bool(b) => Input::Bool(*b),
        Value::Int(i) => Input::Int(*i),
        Value::Float(f) => Input::Float(*f),
        Value::Str(s) => Input::Str(s.clone()),
        Value::List(items) => Input::List(items.iter().map(decode).collect::<Result<_, _>>()?),
        Value::Map(map) => {
            let tz = || match map.get("tz") {
                Some(t) => decode_tz(t),
                None => Ok(None),
            };
            match desc.get("kind")?.as_str()? {
                "datetime" => {
                    let class = match desc.get("class")?.as_str()? {
                        "stdlib" => DtClass::Stdlib,
                        "pendulum" => DtClass::Pendulum,
                        _ => DtClass::Pydantic,
                    };
                    let f = fields(desc.get("fields")?, 7)?;
                    let n = Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6]).map_err(py)?;
                    let fold = opt(map, "fold").map_or(Ok(0), Value::as_i64)?;
                    Input::DateTime(DateTime::new(
                        n,
                        u8::try_from(fold).map_err(|_| err("fold"))?,
                        tz()?,
                        class,
                    ))
                }
                "date" => {
                    let class = match desc.get("class")?.as_str()? {
                        "stdlib" => DateClass::Stdlib,
                        "pendulum" => DateClass::Pendulum,
                        _ => DateClass::Pydantic,
                    };
                    let f = fields(desc.get("fields")?, 3)?;
                    Input::Date(Date::new(f[0], f[1], f[2], class).map_err(py)?)
                }
                "time" => {
                    let class = match desc.get("class")?.as_str()? {
                        "stdlib" => TimeClass::Stdlib,
                        "pendulum" => TimeClass::Pendulum,
                        _ => TimeClass::Eos,
                    };
                    let f = fields(desc.get("fields")?, 4)?;
                    let mut t = Time::new(f[0], f[1], f[2], f[3], tz()?, class).map_err(py)?;
                    let fold = opt(map, "fold").map_or(Ok(0), Value::as_i64)?;
                    t.fold = u8::try_from(fold).map_err(|_| err("fold"))?;
                    Input::Time(t)
                }
                "duration" => {
                    let get = |k: &str| opt(map, k).map_or(Ok(Num::ZERO), num);
                    let (days, seconds, us) = (get("days")?, get("seconds")?, get("microseconds")?);
                    let z = Num::ZERO;
                    match desc.get("class")?.as_str()? {
                        "timedelta" => Input::Duration(Duration::timedelta(
                            TimeDelta::new(days, seconds, us, z, z, z, z).map_err(py)?,
                        )),
                        class => {
                            let int = |k: &str| opt(map, k).map_or(Ok(0), Value::as_i64);
                            let class = if class == "pendulum" {
                                DurClass::Pendulum
                            } else {
                                DurClass::Pydantic
                            };
                            Input::Duration(
                                Duration::new(
                                    days,
                                    seconds,
                                    us,
                                    get("milliseconds")?,
                                    get("minutes")?,
                                    get("hours")?,
                                    get("weeks")?,
                                    int("years")?,
                                    int("months")?,
                                    class,
                                )
                                .map_err(py)?,
                            )
                        }
                    }
                }
                "interval" => match (decode(desc.get("start")?)?, decode(desc.get("end")?)?) {
                    (Input::DateTime(a), Input::DateTime(b)) => {
                        Input::Duration(duration::interval(&a, &b, false).map_err(py)?)
                    }
                    (Input::Date(a), Input::Date(b)) => {
                        Input::Duration(duration::date_interval(&a, &b, false).map_err(py)?)
                    }
                    _ => return Err(err("the ends of an interval")),
                },
                other => return Err(err(format!("unknown descriptor {other}"))),
            }
        }
        other => return Err(err(format!("cannot decode {}", other.describe()))),
    })
}

fn datetime(desc: &Value) -> Result<DateTime, Error> {
    match decode(desc)? {
        Input::DateTime(d) => Ok(d),
        other => Err(err(format!("not a date-time: {other:?}"))),
    }
}

fn duration(desc: &Value) -> Result<Duration, Error> {
    match decode(desc)? {
        Input::Duration(d) => Ok(d),
        other => Err(err(format!("not a duration: {other:?}"))),
    }
}

fn opt_duration(desc: &Value) -> Result<Option<Duration>, Error> {
    if desc.is_null() {
        return Ok(None);
    }
    duration(desc).map(Some)
}

fn time(desc: &Value) -> Result<Time, Error> {
    match decode(desc)? {
        Input::Time(t) => Ok(t),
        other => Err(err(format!("not a time: {other:?}"))),
    }
}

fn day_of_week(value: &Value) -> Result<Option<DayOfWeek>, Error> {
    Ok(match value {
        Value::Null => None,
        Value::Bool(b) => Some(DayOfWeek::Int(i64::from(*b))),
        Value::Int(i) => Some(DayOfWeek::Int(*i)),
        Value::Str(s) => Some(DayOfWeek::Str(s.clone())),
        other => return Err(err(format!("day_of_week {}", other.describe()))),
    })
}

/// The typed fields of a window descriptor, and its `value` (`Some` for a
/// `ValueTimeWindow`).
fn init(desc: &Value) -> Result<(TimeWindowInit, Option<Option<f64>>), Error> {
    let map = desc.as_map()?;
    let mut init = TimeWindowInit::new(time(desc.get("start_time")?)?);
    // A key that is present is validated, also as None.
    init.duration = map.get("duration").map(decode).transpose()?;
    init.end_time = opt(map, "end_time").map(time).transpose()?;
    init.day_of_week = map.get("day_of_week").map_or(Ok(None), day_of_week)?;
    init.date = match opt(map, "date").map(decode).transpose()? {
        None => None,
        Some(Input::Date(d)) => Some(d),
        Some(other) => return Err(err(format!("date {other:?}"))),
    };
    init.month = opt(map, "month").map(Value::as_i64).transpose()?;
    init.locale = opt(map, "locale")
        .map(|v| v.as_str().map(str::to_owned))
        .transpose()?;
    let value = match map.get("value") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Int(i)) => {
            #[allow(clippy::cast_precision_loss)] // the float() of pydantic
            let v = *i as f64;
            Some(Some(v))
        }
        Some(v) => Some(Some(v.as_f64()?)),
    };
    Ok((init, value))
}

fn process_names(value: &Value) -> Result<Vec<String>, Error> {
    if value.is_null() {
        return Ok(C_DAY_NAMES.iter().map(|s| (*s).to_owned()).collect());
    }
    value
        .as_list()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

fn names_array(names: &[String]) -> Result<[&str; 7], Error> {
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    refs.try_into().map_err(|_| err("not 7 day names"))
}

fn window(desc: &Value) -> Result<ValueTimeWindow, Error> {
    let (init, value) = init(desc)?;
    let built = match value {
        None => TimeWindow::new(init, &C_DAY_NAMES).map(|w| ValueTimeWindow {
            window: w,
            value: None,
        }),
        Some(value) => ValueTimeWindow::new(init, value, &C_DAY_NAMES),
    };
    built.map_err(|e| err(format!("the window does not build: {e:?}")))
}

fn plain_window(desc: &Value) -> Result<TimeWindow, Error> {
    Ok(window(desc)?.window)
}

// ---------------------------------------------------------------- encoding

fn s(v: impl Into<String>) -> Value {
    Value::Str(v.into())
}

fn int(v: i64) -> Value {
    Value::Int(v)
}

fn map(entries: Vec<(&str, Value)>) -> Value {
    Value::map(entries)
}

fn us(delta: &TimeDelta) -> i64 {
    i64::try_from(delta.total_microseconds()).unwrap_or(i64::MAX)
}

fn encode_tz(tz: Option<&Tz>) -> Value {
    match tz {
        None => Value::Null,
        Some(Tz::Zone(z)) => {
            let kind = if z.class == ZoneClass::Pendulum {
                "Timezone"
            } else {
                "ZoneInfo"
            };
            let key = z.key.as_deref().map_or(Value::Null, |k| s(k.to_owned()));
            map(vec![("type", s(kind)), ("key", key)])
        }
        Some(Tz::Fixed(f)) => map(vec![
            ("type", s("FixedTimezone")),
            ("offset", int(f.offset)),
            ("name", s(f.name.clone())),
        ]),
        Some(Tz::Std(t)) => map(vec![
            ("type", s("timezone")),
            ("offset_us", int(us(&t.offset))),
            ("name", s(t.default_name())),
        ]),
        // pydantic-core's `TzInfo`, as the replay of eos-time writes it.
        Some(Tz::Core(c)) => map(vec![
            ("type", s("TzInfo")),
            ("seconds", int(i64::from(c.seconds))),
        ]),
    }
}

fn wall_us(n: &Naive) -> i64 {
    let days = ymd_to_ordinal(n.year, n.month, n.day) - EPOCH_ORDINAL;
    ((days * 86400 + i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second))
        * 1_000_000)
        + i64::from(n.microsecond)
}

fn encode_datetime(dt: &DateTime) -> PyResult<Value> {
    let n = dt.n;
    let class = match dt.class {
        DtClass::Stdlib => "stdlib",
        DtClass::Pendulum => "pendulum",
        DtClass::Pydantic => "pydantic",
    };
    let mut entries = vec![
        ("kind", s("datetime")),
        ("class", s(class)),
        (
            "fields",
            Value::list([
                n.year,
                i64::from(n.month),
                i64::from(n.day),
                i64::from(n.hour),
                i64::from(n.minute),
                i64::from(n.second),
                i64::from(n.microsecond),
            ]),
        ),
        ("fold", int(i64::from(dt.fold))),
        ("tz", encode_tz(dt.tz.as_ref())),
    ];
    if let Some(offset) = dt.utcoffset()? {
        entries.push(("offset_us", int(us(&offset))));
        entries.push(("epoch_us", int(wall_us(&n) - us(&offset))));
        entries.push(("tzname", dt.tzname().map_or(Value::Null, Value::Str)));
        entries.push(("dst_us", dt.dst()?.map_or(Value::Null, |d| int(us(&d)))));
    }
    Ok(map(entries))
}

fn encode_opt_datetime(dt: Option<&DateTime>) -> PyResult<Value> {
    dt.map_or(Ok(Value::Null), encode_datetime)
}

fn encode_date(d: &Date) -> Value {
    let class = match d.class {
        DateClass::Stdlib => "stdlib",
        DateClass::Pendulum => "pendulum",
        DateClass::Pydantic => "pydantic",
    };
    map(vec![
        ("kind", s("date")),
        ("class", s(class)),
        (
            "fields",
            Value::list([d.year, i64::from(d.month), i64::from(d.day)]),
        ),
    ])
}

fn encode_time(t: &Time) -> Value {
    let class = match t.class {
        TimeClass::Stdlib => "stdlib",
        TimeClass::Pendulum => "pendulum",
        TimeClass::Eos => "eos",
    };
    map(vec![
        ("kind", s("time")),
        ("class", s(class)),
        (
            "fields",
            Value::list([
                i64::from(t.hour),
                i64::from(t.minute),
                i64::from(t.second),
                i64::from(t.microsecond),
            ]),
        ),
        ("fold", int(i64::from(t.fold))),
        ("tz", encode_tz(t.tz.as_ref())),
    ])
}

fn encode_duration(d: &Duration) -> PyResult<Value> {
    let class = match d.class {
        DurClass::Timedelta => "timedelta",
        DurClass::Pendulum => "pendulum",
        DurClass::Pydantic => "pydantic",
        DurClass::Interval => "interval",
    };
    let mut entries = vec![
        ("kind", s("duration")),
        ("class", s(class)),
        ("days", int(d.days())),
        ("seconds", int(d.seconds())),
        ("microseconds", int(d.microseconds())),
    ];
    if let Some(i) = &d.interval {
        for (key, end) in [("start", &i.start), ("end", &i.end)] {
            entries.push((
                key,
                match end {
                    IntervalEnd::DateTime(dt) => encode_datetime(dt)?,
                    IntervalEnd::Date(d) => encode_date(d),
                },
            ));
        }
        entries.push(("invert", Value::Bool(i.invert)));
    }
    if d.class != DurClass::Timedelta {
        entries.push(("years", int(d.years())));
        entries.push(("months", int(d.months())));
        entries.push(("words", s(d.in_words())));
    }
    Ok(map(entries))
}

fn encode_opt_duration(d: Option<&Duration>) -> PyResult<Value> {
    d.map_or(Ok(Value::Null), encode_duration)
}

fn encode_day(day: Option<&DayOfWeek>) -> Value {
    match day {
        None => Value::Null,
        Some(DayOfWeek::Int(i)) => int(*i),
        Some(DayOfWeek::Str(name)) => s(name.clone()),
    }
}

fn encode_window(w: &TimeWindow, value: Option<Option<f64>>) -> PyResult<Value> {
    let mut entries = vec![
        ("start_time", encode_time(&w.start_time)),
        ("duration", encode_duration(&w.duration)?),
        (
            "end_time",
            w.end_time.as_ref().map_or(Value::Null, encode_time),
        ),
        ("day_of_week", encode_day(w.day_of_week.as_ref())),
        ("date", w.date.as_ref().map_or(Value::Null, encode_date)),
        ("month", w.month.map_or(Value::Null, int)),
        ("locale", w.locale.clone().map_or(Value::Null, Value::Str)),
    ];
    if let Some(value) = value {
        entries.push(("value", value.map_or(Value::Null, Value::Float)));
    }
    Ok(map(entries))
}

fn tuple(items: Vec<Value>) -> Value {
    map(vec![("kind", s("tuple")), ("items", Value::List(items))])
}

fn window_ref(index: usize) -> Value {
    map(vec![
        ("kind", s("window")),
        ("index", int(i64::try_from(index).unwrap_or(i64::MAX))),
    ])
}

// ---------------------------------------------------------------- replaying

/// `START` of the recorder: the clock when the modelled process started.
const START: i64 = 1_718_446_830_123_456;

fn context(call: &Call) -> Result<Context, Error> {
    let ctx = call.arg("ctx")?;
    let now = ctx.get("now")?.as_i64()?;
    let mut context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
    context.start_us = START;
    context.pendulum_local = match ctx.get("local")? {
        Value::Null => None,
        local => Some(local.as_str()?.to_owned()),
    };
    Ok(context)
}

fn check(call: &Call, outcome: Outcome) -> Result<(), Mismatch> {
    call.compare_outcome(outcome)
}

/// Replays every call of the case `name` with `run` in the context of the call.
fn replay(name: &str, run: impl Fn(&Call) -> Result<Outcome, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = with_context(context(call)?, || run(call))?;
        report.add(check(call, outcome));
    }
    report.finish();
    Ok(())
}

/// Replays a case without context (the small items).
fn replay_plain(name: &str, run: impl Fn(&Call) -> Result<Outcome, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(check(call, run(call)?));
    }
    report.finish();
    Ok(())
}

fn args(call: &Call) -> Result<&[Value], Error> {
    call.arg("args")?.as_list()
}

fn arg(args: &[Value], i: usize) -> Result<&Value, Error> {
    args.get(i).ok_or_else(|| err(format!("no argument {i}")))
}

/// The optional reference date at `i` (absent: `None`).
fn opt_ref(args: &[Value], i: usize) -> Result<Option<DateTime>, Error> {
    args.get(i).map(datetime).transpose()
}

// ---------------------------------------------------------------- constructors and validators

#[test]
fn time_window() -> Result<(), Error> {
    replay("timewindow/time_window", |call| {
        let (init, value) = init(call.arg("fields")?)?;
        let names = process_names(call.arg("day_names")?)?;
        let names = names_array(&names)?;
        let built = match value {
            None => TimeWindow::new(init, &names).map(|w| (w, None)),
            Some(v) => ValueTimeWindow::new(init, v, &names).map(|w| (w.window, Some(w.value))),
        };
        Ok(match built {
            Ok((w, value)) => encode_window(&w, value).map_err(TwError::from),
            Err(e) => {
                let loc = Value::List(e.loc.map(s).into_iter().collect());
                match e.failure {
                    Failure::Raised(error) if error.is_value_error() => Ok(map(vec![
                        ("kind", s("validation_error")),
                        ("loc", loc),
                        ("type", s("value_error")),
                        ("msg", s(format!("Value error, {error}"))),
                    ])),
                    Failure::Raised(error) => Err(error),
                    Failure::Constraint(c) => Ok(map(vec![
                        ("kind", s("validation_error")),
                        ("loc", loc),
                        ("type", s(c.error_type())),
                        ("msg", s(c.message())),
                    ])),
                }
            }
        })
    })
}

#[test]
fn require_naive_time() -> Result<(), Error> {
    replay("timewindow/require_naive_time", |call| {
        let value = call.arg("value")?;
        let value = if value.is_null() {
            None
        } else {
            Some(time(value)?)
        };
        Ok(Ok(TimeWindow::require_naive_time(value)
            .as_ref()
            .map_or(Value::Null, encode_time)))
    })
}

#[test]
fn transform_to_duration() -> Result<(), Error> {
    replay("timewindow/transform_to_duration", |call| {
        let value = decode(call.arg("value")?)?;
        Ok(TimeWindow::transform_to_duration(&value)
            .and_then(|d| encode_duration(&d).map_err(TwError::from)))
    })
}

#[test]
fn serialize_duration() -> Result<(), Error> {
    replay("timewindow/serialize_duration", |call| {
        let value = duration(call.arg("value")?)?;
        Ok(TimeWindow::serialize_duration(&value).map(Value::Str))
    })
}

#[test]
fn validate_day_of_week_with_locale() -> Result<(), Error> {
    replay("timewindow/validate_day_of_week_with_locale", |call| {
        let names = process_names(call.arg("day_names")?)?;
        let names = names_array(&names)?;
        let mut w = TimeWindow {
            start_time: Time::new(0, 0, 0, 0, None, TimeClass::Eos).map_err(py)?,
            duration: cfg::zero_duration(),
            end_time: None,
            day_of_week: day_of_week(call.arg("day_of_week")?)?,
            date: None,
            month: None,
            locale: match call.arg("locale")? {
                Value::Null => None,
                v => Some(v.as_str()?.to_owned()),
            },
        };
        Ok(w.validate_day_of_week_with_locale(&names)
            .map(|()| encode_day(w.day_of_week.as_ref())))
    })
}

/// How the target writes Babel's folder of locale data in a message (`LOCALE_DATA`).
const LOCALE_DATA: &str = "<locale-data>";

#[test]
fn day_names() -> Result<(), Error> {
    // The folder is the only setting of the process the replay changes; no other test reads
    // it.
    babel::set_locale_data_dir(LOCALE_DATA);
    replay("timewindow/day_names", |call| {
        let mut out = Vec::new();
        for locale in call.arg("locale")?.as_list()? {
            out.push(match babel::day_names(locale.as_str()?) {
                Ok(names) => Value::list(names.map(s)),
                Err(e) => {
                    let class = s(eos_numeric::PyException::class_name(&e));
                    match (e.errno(), e.strerror(), e.filename()) {
                        (Some(errno), Some(strerror), Some(filename)) => {
                            let relative = filename
                                .strip_prefix(LOCALE_DATA)
                                .and_then(|name| name.strip_prefix('/'))
                                .unwrap_or(filename);
                            map(vec![
                                ("error", class),
                                ("errno", Value::Int(i64::from(errno))),
                                ("strerror", s(strerror)),
                                ("filename", s(relative)),
                                ("message", s(e.to_string())),
                            ])
                        }
                        _ => map(vec![("error", class), ("message", s(e.to_string()))]),
                    }
                }
            });
        }
        Ok(Ok(Value::List(out)))
    })
}

// ---------------------------------------------------------------- window methods

fn window_method(call: &Call) -> Result<Outcome, Error> {
    let w = plain_window(call.arg("window")?)?;
    let a = args(call)?;
    let method = call.arg("method")?.as_str()?;
    let outcome: Outcome = match method {
        "_window_start_end" => {
            w.window_start_end(&datetime(arg(a, 0)?)?)
                .and_then(|(start, end)| {
                    Ok(tuple(vec![
                        encode_datetime(&start)?,
                        encode_datetime(&end)?,
                    ]))
                })
        }
        "_matches_start_date" => w
            .matches_start_date(&datetime(arg(a, 0)?)?)
            .map(Value::Bool),
        "contains" => w
            .contains(&datetime(arg(a, 0)?)?, opt_duration(arg(a, 1)?)?.as_ref())
            .map(Value::Bool),
        "earliest_start_time" => w
            .earliest_start_time(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .and_then(|t| Ok(encode_opt_datetime(t.as_ref())?)),
        "latest_start_time" => w
            .latest_start_time(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .and_then(|t| Ok(encode_opt_datetime(t.as_ref())?)),
        "can_fit_duration" => w
            .can_fit_duration(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .map(Value::Bool),
        "available_duration" => w
            .available_duration(opt_ref(a, 0)?.as_ref())
            .and_then(|d| Ok(encode_opt_duration(d.as_ref())?)),
        other => return Err(err(format!("unknown method {other}"))),
    };
    Ok(outcome)
}

#[test]
fn window_method_window_start_end() -> Result<(), Error> {
    replay("timewindow/window_method_window_start_end", window_method)
}

#[test]
fn window_method_matches_start_date() -> Result<(), Error> {
    replay("timewindow/window_method_matches_start_date", window_method)
}

#[test]
fn window_method_contains() -> Result<(), Error> {
    replay("timewindow/window_method_contains", window_method)
}

#[test]
fn window_method_earliest_start_time() -> Result<(), Error> {
    replay(
        "timewindow/window_method_earliest_start_time",
        window_method,
    )
}

#[test]
fn window_method_latest_start_time() -> Result<(), Error> {
    replay("timewindow/window_method_latest_start_time", window_method)
}

#[test]
fn window_method_can_fit_duration() -> Result<(), Error> {
    replay("timewindow/window_method_can_fit_duration", window_method)
}

#[test]
fn window_method_available_duration() -> Result<(), Error> {
    replay("timewindow/window_method_available_duration", window_method)
}

#[test]
fn contains_sweep() -> Result<(), Error> {
    replay("timewindow/contains_sweep", |call| {
        let windows: Vec<TimeWindow> = call
            .arg("windows")?
            .as_list()?
            .iter()
            .map(plain_window)
            .collect::<Result<_, _>>()?;
        let zone = tz::zone(call.arg("zone")?.as_str()?, ZoneClass::Pendulum).map_err(py)?;
        let wall = call.arg("wall")?.as_array()?;
        let rows = wall.to_i64()?;
        let dur = opt_duration(call.arg("duration")?)?;
        let mut out = Vec::with_capacity(rows.len() / 8 * windows.len());
        for row in rows.chunks(8) {
            let n =
                Naive::new(row[0], row[1], row[2], row[3], row[4], row[5], row[6]).map_err(py)?;
            let fold = u8::try_from(row[7]).map_err(|_| err("fold"))?;
            let t = DateTime::new(n, fold, Some(zone.clone()), DtClass::Pendulum);
            for w in &windows {
                match w.contains(&t, dur.as_ref()) {
                    Ok(inside) => out.push(i8::from(inside)),
                    Err(e) => return Ok(Err(e)),
                }
            }
        }
        let shape = [rows.len() / 8, windows.len()];
        Ok(Ok(Value::Array(Array::from_i8(&shape, &out))))
    })
}

#[test]
fn to_array_sweep() -> Result<(), Error> {
    replay("timewindow/to_array_sweep", |call| {
        let shapes = call.arg("shapes")?.as_list()?;
        let values = call.arg("values")?.to_f64s()?;
        let count = call.sweep_count()?;
        if values.len() != count * shapes.len() {
            return Err(err("not one value per shape and row"));
        }
        let start = datetime(call.arg("start")?)?;
        let end = datetime(call.arg("end")?)?;
        let interval = duration(call.arg("interval")?)?;
        let dropna = call.arg("dropna")?.as_bool()?;
        let mut out = Vec::new();
        let mut steps = None;
        for row in values.chunks(shapes.len()) {
            let mut windows = Vec::with_capacity(shapes.len());
            for (shape, v) in shapes.iter().zip(row) {
                let mut window = window(shape)?;
                window.value = Some(*v);
                windows.push(window);
            }
            let sequence = ValueTimeWindowSequence::new(windows);
            match sequence.to_array(&start, &end, &interval, dropna, "context", true) {
                Ok(array) => {
                    if *steps.get_or_insert(array.len()) != array.len() {
                        return Err(err("rows of different lengths"));
                    }
                    out.extend(array);
                }
                Err(e) => return Ok(Err(e)),
            }
        }
        let shape = [count, steps.unwrap_or(0)];
        let matrix = NdArray::from_vec(&shape, out).map_err(|e| err(format!("{e:?}")))?;
        Ok(Ok(Value::from(&matrix)))
    })
}

// ---------------------------------------------------------------- sequences

/// A window and its index in the recorded list (the identity of the reference).
#[derive(Clone, Debug)]
struct Tagged {
    window: TimeWindow,
    index: usize,
}

impl AsWindow for Tagged {
    fn window(&self) -> &TimeWindow {
        &self.window
    }
}

fn tagged_ref(w: &Tagged) -> Value {
    window_ref(w.index)
}

fn indices<W>(windows: &[W], index: impl Fn(&W) -> usize) -> Value {
    Value::List(windows.iter().map(|w| window_ref(index(w))).collect())
}

fn sequence_outcome(result: Result<Value, TwError>, windows: Value) -> Outcome {
    result.map(|r| map(vec![("result", r), ("windows", windows)]))
}

fn array_outcome(r: eos_timewindow::Result<Vec<f64>>) -> Outcome {
    r.map(Value::from)
}

fn grid(a: &[Value]) -> Result<(DateTime, DateTime, Duration), Error> {
    Ok((
        datetime(arg(a, 0)?)?,
        datetime(arg(a, 1)?)?,
        duration(arg(a, 2)?)?,
    ))
}

fn cycle_value(cycle: Cycle) -> Value {
    match cycle {
        Cycle::Int(i) => int(i),
        Cycle::Big(f) => map(vec![("kind", s("bigint")), ("repr", s(format!("{f:.0}")))]),
    }
}

/// The methods of `TimeWindowSequence`, on windows that know their recorded index.
fn time_window_sequence(call: &Call, method: &str, a: &[Value]) -> Result<Outcome, Error> {
    let windows: Vec<Tagged> = call
        .arg("windows")?
        .as_list()?
        .iter()
        .enumerate()
        .map(|(index, desc)| {
            Ok(Tagged {
                window: plain_window(desc)?,
                index,
            })
        })
        .collect::<Result<_, Error>>()?;
    let count = windows.len();
    let mut seq = TimeWindowSequence::new(windows);
    let refs = |v: Vec<&Tagged>| Value::List(v.into_iter().map(tagged_ref).collect());
    let result: Result<Value, TwError> = match method {
        "contains" => seq
            .contains(&datetime(arg(a, 0)?)?, opt_duration(arg(a, 1)?)?.as_ref())
            .map(Value::Bool),
        "earliest_start_time" => seq
            .earliest_start_time(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .and_then(|t| Ok(encode_opt_datetime(t.as_ref())?)),
        "latest_start_time" => seq
            .latest_start_time(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .and_then(|t| Ok(encode_opt_datetime(t.as_ref())?)),
        "can_fit_duration" => seq
            .can_fit_duration(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .map(Value::Bool),
        "available_duration" => seq
            .available_duration(opt_ref(a, 0)?.as_ref())
            .and_then(|d| Ok(encode_opt_duration(d.as_ref())?)),
        "get_applicable_windows" => seq
            .get_applicable_windows(opt_ref(a, 0)?.as_ref())
            .map(refs),
        "find_windows_for_duration" => seq
            .find_windows_for_duration(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .map(refs),
        "get_all_possible_start_times" => seq
            .get_all_possible_start_times(&duration(arg(a, 0)?)?, opt_ref(a, 1)?.as_ref())
            .and_then(|found| {
                let mut items = Vec::new();
                for (earliest, latest, w) in found {
                    items.push(tuple(vec![
                        encode_datetime(&earliest)?,
                        encode_datetime(&latest)?,
                        tagged_ref(w),
                    ]));
                }
                Ok(Value::List(items))
            }),
        "to_array" => {
            let (start, end, interval) = grid(a)?;
            array_outcome(seq.to_array(
                &start,
                &end,
                &interval,
                arg(a, 3)?.as_bool()?,
                arg(a, 4)?.as_str()?,
                arg(a, 5)?.as_bool()?,
            ))
        }
        "__len__" => Ok(int(i64::try_from(seq.len()).unwrap_or(i64::MAX))),
        "__getitem__" => seq.get(arg(a, 0)?.as_i64()?).map(tagged_ref),
        "__iter__" => Ok(Value::List(seq.iter().map(tagged_ref).collect())),
        "remove_window" => seq
            .remove_window(arg(a, 0)?.as_i64()?)
            .map(|w| tagged_ref(&w)),
        "clear_windows" => {
            seq.clear_windows();
            Ok(Value::Null)
        }
        "add_window" => {
            seq.add_window(Tagged {
                window: plain_window(arg(a, 0)?)?,
                index: count,
            });
            Ok(Value::Null)
        }
        "sort_windows_by_start_time" => seq
            .sort_windows_by_start_time(opt_ref(a, 0)?.as_ref())
            .map(|()| Value::Null),
        other => return Err(err(format!("unknown method {other}"))),
    };
    Ok(sequence_outcome(result, indices(&seq.windows, |w| w.index)))
}

fn value_windows(call: &Call) -> Result<Vec<ValueTimeWindow>, Error> {
    call.arg("windows")?.as_list()?.iter().map(window).collect()
}

fn value_sequence(call: &Call, method: &str, a: &[Value]) -> Result<Outcome, Error> {
    let seq = ValueTimeWindowSequence::new(value_windows(call)?);
    let result = match method {
        "to_array" => {
            let (start, end, interval) = grid(a)?;
            array_outcome(seq.to_array(
                &start,
                &end,
                &interval,
                arg(a, 3)?.as_bool()?,
                arg(a, 4)?.as_str()?,
                arg(a, 5)?.as_bool()?,
            ))
        }
        "get_value_for_datetime" => seq
            .get_value_for_datetime(&datetime(arg(a, 0)?)?)
            .map(Value::Float),
        other => return Err(err(format!("unknown method {other}"))),
    };
    let order: Vec<usize> = (0..seq.len()).collect();
    Ok(sequence_outcome(result, indices(&order, |i| *i)))
}

fn cycle_sequence(call: &Call, method: &str, a: &[Value]) -> Result<Outcome, Error> {
    let seq = CycleTimeWindowSequence::new(value_windows(call)?);
    let result = match method {
        "num_cycles" => seq
            .num_cycles()
            .map(|n| int(i64::try_from(n).unwrap_or(i64::MAX))),
        "cycle_indices" => seq
            .cycle_indices()
            .map(|cycles| Value::List(cycles.into_iter().map(cycle_value).collect())),
        "cycle_windows" => seq
            .cycle_windows(arg(a, 0)?.as_i64()?)
            .map(|places| indices(&places, |i| *i)),
        "cycle_to_array" => {
            let cycle = Cycle::Int(arg(a, 0)?.as_i64()?);
            let (start, end, interval) = grid(&a[1..])?;
            array_outcome(seq.cycle_to_array(
                cycle,
                &start,
                &end,
                &interval,
                arg(a, 4)?.as_bool()?,
                arg(a, 5)?.as_str()?,
                arg(a, 6)?.as_bool()?,
            ))
        }
        "cycles_to_matrix" => {
            let (start, end, interval) = grid(a)?;
            seq.cycles_to_matrix(&start, &end, &interval)
                .map(|(cycles, matrix)| {
                    tuple(vec![
                        Value::List(cycles.into_iter().map(cycle_value).collect()),
                        Value::from(&matrix),
                    ])
                })
        }
        other => return Err(err(format!("unknown method {other}"))),
    };
    let order: Vec<usize> = (0..seq.len()).collect();
    Ok(sequence_outcome(result, indices(&order, |i| *i)))
}

fn sequence_method(call: &Call) -> Result<Outcome, Error> {
    let method = call.arg("method")?.as_str()?;
    let a = args(call)?;
    match call.arg("sequence")?.as_str()? {
        "TimeWindowSequence" => time_window_sequence(call, method, a),
        "ValueTimeWindowSequence" => value_sequence(call, method, a),
        "CycleTimeWindowSequence" => cycle_sequence(call, method, a),
        other => Err(err(format!("unknown sequence {other}"))),
    }
}

#[test]
fn sequence_method_cycle_indices() -> Result<(), Error> {
    replay("timewindow/sequence_method_cycle_indices", sequence_method)
}

#[test]
fn sequence_method_cycle_windows() -> Result<(), Error> {
    replay("timewindow/sequence_method_cycle_windows", sequence_method)
}

#[test]
fn sequence_method_contains() -> Result<(), Error> {
    replay("timewindow/sequence_method_contains", sequence_method)
}

#[test]
fn sequence_method_earliest_start_time() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_earliest_start_time",
        sequence_method,
    )
}

#[test]
fn sequence_method_latest_start_time() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_latest_start_time",
        sequence_method,
    )
}

#[test]
fn sequence_method_can_fit_duration() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_can_fit_duration",
        sequence_method,
    )
}

#[test]
fn sequence_method_available_duration() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_available_duration",
        sequence_method,
    )
}

#[test]
fn sequence_method_get_applicable_windows() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_get_applicable_windows",
        sequence_method,
    )
}

#[test]
fn sequence_method_find_windows_for_duration() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_find_windows_for_duration",
        sequence_method,
    )
}

#[test]
fn sequence_method_get_all_possible_start_times() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_get_all_possible_start_times",
        sequence_method,
    )
}

#[test]
fn sequence_method_sort_windows_by_start_time() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_sort_windows_by_start_time",
        sequence_method,
    )
}

#[test]
fn sequence_method_to_array() -> Result<(), Error> {
    replay("timewindow/sequence_method_to_array", sequence_method)
}

#[test]
fn sequence_method_len() -> Result<(), Error> {
    replay("timewindow/sequence_method_len", sequence_method)
}

#[test]
fn sequence_method_iter() -> Result<(), Error> {
    replay("timewindow/sequence_method_iter", sequence_method)
}

#[test]
fn sequence_method_getitem() -> Result<(), Error> {
    replay("timewindow/sequence_method_getitem", sequence_method)
}

#[test]
fn sequence_method_remove_window() -> Result<(), Error> {
    replay("timewindow/sequence_method_remove_window", sequence_method)
}

#[test]
fn sequence_method_clear_windows() -> Result<(), Error> {
    replay("timewindow/sequence_method_clear_windows", sequence_method)
}

#[test]
fn sequence_method_add_window() -> Result<(), Error> {
    replay("timewindow/sequence_method_add_window", sequence_method)
}

#[test]
fn sequence_method_get_value_for_datetime() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_get_value_for_datetime",
        sequence_method,
    )
}

#[test]
fn sequence_method_num_cycles() -> Result<(), Error> {
    replay("timewindow/sequence_method_num_cycles", sequence_method)
}

#[test]
fn sequence_method_cycle_to_array() -> Result<(), Error> {
    replay("timewindow/sequence_method_cycle_to_array", sequence_method)
}

#[test]
fn sequence_method_cycles_to_matrix() -> Result<(), Error> {
    replay(
        "timewindow/sequence_method_cycles_to_matrix",
        sequence_method,
    )
}

// ---------------------------------------------------------------- small items

fn environ(call: &Call) -> Result<BTreeMap<String, String>, Error> {
    call.arg("environ")?
        .as_map()?
        .iter()
        .map(|(k, v)| Ok((k.clone(), v.as_str()?.to_owned())))
        .collect()
}

#[test]
fn config_save_mode() -> Result<(), Error> {
    replay_plain("timewindow/config_save_mode", |call| {
        Ok(cfg::ConfigSaveMode::from_value(call.arg("value")?.as_str()?).map(|m| s(m.value())))
    })
}

#[test]
fn config_scope() -> Result<(), Error> {
    replay_plain("timewindow/config_scope", |call| {
        Ok(cfg::ConfigScope::from_value(call.arg("value")?.as_str()?).map(|m| s(m.value())))
    })
}

#[test]
fn is_home_assistant_addon() -> Result<(), Error> {
    replay_plain("timewindow/is_home_assistant_addon", |call| {
        Ok(Ok(Value::Bool(cfg::is_home_assistant_addon(&environ(
            call,
        )?))))
    })
}

#[test]
fn runtime_environment() -> Result<(), Error> {
    replay_plain("timewindow/runtime_environment", |call| {
        Ok(cfg::runtime_environment(
            &environ(call)?,
            call.arg("version")?.as_str()?,
            call.arg("dockerenv")?.as_bool()?,
        )
        .map(Value::Str))
    })
}

/// `to_series(ctx, sequence, windows, args)`: the timestamps and values the Series is
/// built from; the Series itself is pandas' (`series`, no Rust port yet).
#[test]
fn to_series() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("timewindow/to_series")?.calls {
        let a = args(call)?;
        let (start, end, interval) = grid(a)?;
        let (dropna, boundary, align) = (
            arg(a, 3)?.as_bool()?,
            arg(a, 4)?.as_str()?,
            arg(a, 5)?.as_bool()?,
        );
        let outcome = with_context(context(call)?, || -> Result<_, Error> {
            Ok(match call.arg("sequence")?.as_str()? {
                "ValueTimeWindowSequence" => ValueTimeWindowSequence::new(value_windows(call)?)
                    .to_series(&start, &end, &interval, dropna, boundary, align),
                _ => {
                    let windows = call
                        .arg("windows")?
                        .as_list()?
                        .iter()
                        .map(plain_window)
                        .collect::<Result<Vec<_>, Error>>()?;
                    TimeWindowSequence::new(windows)
                        .to_series(&start, &end, &interval, dropna, boundary, align)
                }
            })
        })?;
        match outcome {
            Ok((timestamps, values)) => {
                let stamps = timestamps
                    .iter()
                    .map(encode_datetime)
                    .collect::<PyResult<Vec<_>>>()
                    .map_err(py)?;
                report.add(call.compare_result_entry("timestamps", Value::List(stamps)));
                report.add(call.compare_result_entry("values", Value::from(values)));
                // WAITING (eos-pandas-time): the Series pandas builds from them.
                call.skip_result_entry(
                    "series",
                    "pd.Series and pd.DatetimeIndex have no Rust port yet",
                );
            }
            Err(error) => report.add(call.compare_raised(&error)),
        }
    }
    report.finish();
    Ok(())
}
