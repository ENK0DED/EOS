//! Descriptors of date-times and windows of the recorder (`parity/targets/datetimeutil.py`,
//! `parity/targets/timewindow.py`): the Rust values built from them, the results encoded as
//! the recorder encodes them, and the context of a call. Copied from the replay of
//! `eos-timewindow` (`tests/golden_timewindow.rs`), the subset these tests use.

#![allow(dead_code)]

use eos_parity::{Call, Error, Map, Value};
use eos_time::calendar::{EPOCH_ORDINAL, ymd_to_ordinal};
use eos_time::context::{Clock, Context, Environ};
use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass};
use eos_time::datetimeutil::Input;
use eos_time::duration::{self, DurClass, Duration, IntervalEnd};
use eos_time::error::{PyError, PyResult};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, Tz, ZoneClass};
use eos_time::tzdb::TzSource;
use eos_timewindow::configabc::{
    C_DAY_NAMES, DayOfWeek, TimeWindow, TimeWindowInit, ValueTimeWindow,
};

// ---------------------------------------------------------------- decoding

pub fn err(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

pub fn py(e: PyError) -> Error {
    err(format!("decoding raised {}: {e}", e.kind.name()))
}

pub fn num(value: &Value) -> Result<Num, Error> {
    match value {
        Value::Int(i) => Ok(Num::Int(*i)),
        Value::Float(f) => Ok(Num::Float(*f)),
        Value::Bool(b) => Ok(Num::Int(i64::from(*b))),
        other => Err(err(format!("not a number: {}", other.describe()))),
    }
}

pub fn opt<'a>(map: &'a Map, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

pub fn decode_tz(desc: &Value) -> Result<Option<Tz>, Error> {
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

pub fn fields(value: &Value, n: usize) -> Result<Vec<i64>, Error> {
    let mut out: Vec<i64> = value
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    out.resize(n.max(out.len()), 0);
    Ok(out)
}

pub fn decode(desc: &Value) -> Result<Input, Error> {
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

pub fn datetime(desc: &Value) -> Result<DateTime, Error> {
    match decode(desc)? {
        Input::DateTime(d) => Ok(d),
        other => Err(err(format!("not a date-time: {other:?}"))),
    }
}

pub fn duration(desc: &Value) -> Result<Duration, Error> {
    match decode(desc)? {
        Input::Duration(d) => Ok(d),
        other => Err(err(format!("not a duration: {other:?}"))),
    }
}

pub fn time(desc: &Value) -> Result<Time, Error> {
    match decode(desc)? {
        Input::Time(t) => Ok(t),
        other => Err(err(format!("not a time: {other:?}"))),
    }
}

pub fn day_of_week(value: &Value) -> Result<Option<DayOfWeek>, Error> {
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
pub fn init(desc: &Value) -> Result<(TimeWindowInit, Option<Option<f64>>), Error> {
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

pub fn window(desc: &Value) -> Result<ValueTimeWindow, Error> {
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

pub fn plain_window(desc: &Value) -> Result<TimeWindow, Error> {
    Ok(window(desc)?.window)
}

// ---------------------------------------------------------------- encoding

pub fn s(v: impl Into<String>) -> Value {
    Value::Str(v.into())
}

pub fn int(v: i64) -> Value {
    Value::Int(v)
}

pub fn map(entries: Vec<(&str, Value)>) -> Value {
    Value::map(entries)
}

pub fn us(delta: &TimeDelta) -> i64 {
    i64::try_from(delta.total_microseconds()).unwrap_or(i64::MAX)
}

pub fn encode_tz(tz: Option<&Tz>) -> Value {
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

pub fn wall_us(n: &Naive) -> i64 {
    let days = ymd_to_ordinal(n.year, n.month, n.day) - EPOCH_ORDINAL;
    ((days * 86400 + i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second))
        * 1_000_000)
        + i64::from(n.microsecond)
}

pub fn encode_datetime(dt: &DateTime) -> PyResult<Value> {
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

pub fn encode_opt_datetime(dt: Option<&DateTime>) -> PyResult<Value> {
    dt.map_or(Ok(Value::Null), encode_datetime)
}

pub fn encode_date(d: &Date) -> Value {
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

pub fn encode_time(t: &Time) -> Value {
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

pub fn encode_duration(d: &Duration) -> PyResult<Value> {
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

pub fn encode_window(w: &TimeWindow, value: Option<Option<f64>>) -> PyResult<Value> {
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

pub fn tuple(items: Vec<Value>) -> Value {
    map(vec![("kind", s("tuple")), ("items", Value::List(items))])
}

/// `START` of the recorder: the clock when the modelled process started.
const START: i64 = 1_718_446_830_123_456;

/// The files of `ctx["files"]`, written into a new directory for one call and removed
/// when the call is done (as in the replay of `datetimeutil`).
pub struct Files(Option<std::path::PathBuf>);

impl Drop for Files {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Files {
    fn write(files: Option<&Value>) -> Result<Files, Error> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(files) = files else {
            return Ok(Files(None));
        };
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("golden-files-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| err(e.to_string()))?;
        let guard = Files(Some(dir.clone()));
        for (name, hex) in files.as_map()? {
            let hex = hex.as_str()?.as_bytes();
            let bytes = hex
                .chunks(2)
                .map(|pair| {
                    std::str::from_utf8(pair)
                        .ok()
                        .and_then(|p| u8::from_str_radix(p, 16).ok())
                        .ok_or_else(|| err("files: not hex"))
                })
                .collect::<Result<Vec<u8>, Error>>()?;
            std::fs::write(dir.join(name), bytes).map_err(|e| err(e.to_string()))?;
        }
        Ok(guard)
    }
}

/// The context of a call, decoded as the replay of `datetimeutil` does: `now` (the frozen
/// clock), pendulum's `local` zone (`None`: detected), and the optional `start`
/// (dateutil's parser year), `tz` (`TZ` of the C library, `{files}` the directory of
/// `files`) and `files`. An advancing clock (`step`) changes `ctx` itself, which these
/// replays do not compare: it and any other key are refused. Keep the returned files
/// until the call is done.
pub fn context(call: &Call) -> Result<(Context, Files), Error> {
    let ctx = call.arg("ctx")?;
    let keys = ctx.as_map()?;
    if let Some(key) = keys
        .keys()
        .find(|key| !matches!(key.as_str(), "local" | "now" | "start" | "tz" | "files"))
    {
        return Err(err(format!("ctx: the key {key:?} is not replayed here")));
    }
    let now = ctx.get("now")?.as_i64()?;
    let files = Files::write(opt(keys, "files"))?;
    let mut tz = opt(keys, "tz")
        .map(Value::as_str)
        .transpose()?
        .unwrap_or("UTC")
        .to_owned();
    if let Some(dir) = &files.0 {
        tz = tz.replace("{files}", &dir.to_string_lossy());
    }
    let mut context = Context::new(TzSource::Bundled, Environ::tz(&tz), Clock::Frozen(now));
    context.start_us = opt(keys, "start")
        .map(Value::as_i64)
        .transpose()?
        .unwrap_or(START);
    context.pendulum_local = match ctx.get("local")? {
        Value::Null => None,
        local => Some(local.as_str()?.to_owned()),
    };
    Ok((context, files))
}

/// A windows descriptor list as windows with their values.
pub fn windows(value: &Value) -> Result<Vec<ValueTimeWindow>, Error> {
    value.as_list()?.iter().map(window).collect()
}

/// A number of Python: an int or a float.
pub fn number(value: &Value) -> Result<Num, Error> {
    num(value)
}

/// The descriptor of a weekday of a window.
pub fn encode_day(day: Option<&DayOfWeek>) -> Value {
    match day {
        None => Value::Null,
        Some(DayOfWeek::Int(i)) => int(*i),
        Some(DayOfWeek::Str(name)) => s(name.clone()),
    }
}
