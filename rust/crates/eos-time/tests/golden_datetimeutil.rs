//! Replays the golden cases of `akkudoktoreos.utils.datetimeutil` (`parity/targets/datetimeutil.py`).
//!
//! The recorder passes date-times, durations and zones as descriptors (plain dicts); this
//! file builds the Rust values from them, calls the port with the context of the call
//! (pendulum's local zone, the frozen clock, the bundled zone data, `TZ=UTC`) and encodes
//! the result the way the recorder did, so results and exceptions compare bit for bit.

use std::collections::BTreeMap;

use eos_parity::{Array, Call, Case, DType, Error, Map, Mismatch, Report, Value};
use eos_time::calendar::{EPOCH_ORDINAL, ymd_to_ordinal};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{
    Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass, Units, utc_from_timestamp,
};
use eos_time::datetimeutil::{self as dtu, Formatted, Input};
use eos_time::duration::{self, DurClass, Duration, IntervalEnd};
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::formatter::{self, Target};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, Tz, TzArg, ZoneClass};
use eos_time::tzdb::TzSource;
use eos_time::{pyre, pystr};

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
    let kind = desc.get("type")?.as_str()?;
    let tz = match kind {
        "local" => tz::local_timezone().map_err(py)?,
        "Timezone" => tz::zone(desc.get("key")?.as_str()?, ZoneClass::Pendulum).map_err(py)?,
        "ZoneInfo" => tz::zone(desc.get("key")?.as_str()?, ZoneClass::Stdlib).map_err(py)?,
        "FixedTimezone" => {
            let map = desc.as_map()?;
            let name = opt(map, "name").map(Value::as_str).transpose()?;
            tz::fixed(desc.get("offset")?.as_i64()?, name)
        }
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
        Value::Map(map) if !map.contains_key("kind") => Input::Dict(
            map.iter()
                .map(|(k, v)| Ok((k.clone(), decode(v)?)))
                .collect::<Result<_, Error>>()?,
        ),
        Value::Map(map) => {
            let tz = || match map.get("tz") {
                Some(t) => decode_tz(t),
                None => Ok(None),
            };
            match desc.get("kind")?.as_str()? {
                "tuple" => Input::Tuple(
                    desc.get("items")?
                        .as_list()?
                        .iter()
                        .map(decode)
                        .collect::<Result<_, _>>()?,
                ),
                "datetime" => {
                    let class = match desc.get("class")?.as_str()? {
                        "stdlib" => DtClass::Stdlib,
                        "pendulum" => DtClass::Pendulum,
                        _ => DtClass::Pydantic,
                    };
                    let f = fields(desc.get("fields")?, 7)?;
                    let n = Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6]).map_err(py)?;
                    let fold = opt(map, "fold")
                        .map(Value::as_i64)
                        .transpose()?
                        .unwrap_or(0);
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
                    Input::Time(Time::new(f[0], f[1], f[2], f[3], tz()?, class).map_err(py)?)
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
                "interval" => {
                    let absolute = opt(map, "absolute")
                        .map(Value::as_bool)
                        .transpose()?
                        .unwrap_or(false);
                    match (decode(desc.get("start")?)?, decode(desc.get("end")?)?) {
                        (Input::DateTime(a), Input::DateTime(b)) => {
                            Input::Duration(duration::interval(&a, &b, absolute).map_err(py)?)
                        }
                        (Input::Date(a), Input::Date(b)) => {
                            Input::Duration(duration::date_interval(&a, &b, absolute).map_err(py)?)
                        }
                        _ => return Err(err("the ends of an interval")),
                    }
                }
                "zone" => match decode_tz(desc.get("tz")?)? {
                    Some(t) => Input::Zone(t),
                    None => Input::None,
                },
                other => return Err(err(format!("unknown descriptor {other}"))),
            }
        }
        other => return Err(err(format!("cannot decode {}", other.describe()))),
    })
}

fn decode_args(call: &Call, name: &str) -> Result<Input, Error> {
    decode(call.arg(name)?)
}

/// `START` of the recorder: the clock when the modelled process started.
const START: i64 = 1_718_446_830_123_456;

/// The files of `ctx["files"]`, written into a new directory for one call and removed
/// when the call is done.
struct Files(Option<std::path::PathBuf>);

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
        let Some(Value::Map(files)) = files else {
            return Ok(Files(None));
        };
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("golden-files-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| err(e.to_string()))?;
        let guard = Files(Some(dir.clone()));
        for (name, hex) in files {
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

/// The context of a call: `now`, pendulum's `local` zone (`None`: detected), and the
/// optional `start` (dateutil's parser year), `tz` (`TZ` of the C library, `{files}` the
/// directory of `files`) and `step` (an advancing clock).
fn context(call: &Call) -> Result<(Context, Files), Error> {
    let ctx = call.arg("ctx")?;
    let Value::Map(keys) = ctx else {
        return Err(err("ctx is not a dict"));
    };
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
    let clock = match opt(keys, "step") {
        Some(step) => Clock::Advancing {
            start: now,
            step: step.as_i64()?,
        },
        None => Clock::Frozen(now),
    };
    let mut context = Context::new(TzSource::Bundled, Environ::tz(&tz), clock);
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

/// `ctx` after a call with an advancing clock: `reads` is how often it read the clock.
fn ctx_after(call: &Call, reads: i64) -> Result<Value, Error> {
    let Value::Map(keys) = call.arg("ctx")? else {
        return Err(err("ctx is not a dict"));
    };
    let mut keys = keys.clone();
    keys.insert("reads".to_owned(), int(reads));
    Ok(Value::Map(keys))
}

// ---------------------------------------------------------------- encoding

fn s(v: impl Into<String>) -> Value {
    Value::Str(v.into())
}

fn int(v: i64) -> Value {
    Value::Int(v)
}

fn opt_str(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::Str)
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
        // No call of datetimeutil returns a `pydantic_core.TzInfo`.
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
        entries.push(("tzname", opt_str(dt.tzname())));
        entries.push(("dst_us", dt.dst()?.map_or(Value::Null, |d| int(us(&d)))));
    }
    Ok(map(entries))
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

fn encode_timedelta(td: Option<TimeDelta>) -> PyResult<Value> {
    match td {
        None => Ok(Value::Null),
        Some(td) => encode_duration(&Duration::timedelta(td)),
    }
}

fn encode_zone(tz: &Tz) -> Value {
    map(vec![("kind", s("zone")), ("tz", encode_tz(Some(tz)))])
}

fn formatted<T>(r: Formatted<T>, encode: impl FnOnce(&T) -> PyResult<Value>) -> PyResult<Value> {
    match r {
        Formatted::Value(v) => encode(&v),
        Formatted::Text(t) => Ok(s(t)),
    }
}

// ---------------------------------------------------------------- comparing

/// Compares the outcome of a call with the recorded result or exception: class, message
/// and every cause (the cases record causes).
fn check(call: &Call, outcome: PyResult<Value>) -> Result<(), Mismatch> {
    call.compare_outcome(outcome)
}

/// Replays every call of the case `name` with `run`.
fn replay(name: &str, run: impl Fn(&Call) -> Result<PyResult<Value>, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let (ctx, _files) = context(call)?;
        // The clone shares the process, so it sees the clock reads of the call.
        let probe = ctx.clone();
        let outcome = with_context(ctx, || run(call))?;
        report.add(check(call, outcome));
        if call.changed().any(|n| n == "ctx") {
            report.add(call.compare_after("ctx", ctx_after(call, probe.clock_reads())?));
        }
    }
    report.finish();
    Ok(())
}

fn datetime_arg(call: &Call, name: &str) -> Result<DateTime, Error> {
    match decode_args(call, name)? {
        Input::DateTime(d) => Ok(d),
        other => Err(err(format!("{name} is not a date-time: {other:?}"))),
    }
}

// ---------------------------------------------------------------- cases

#[test]
fn to_datetime() -> Result<(), Error> {
    replay("datetimeutil/to_datetime", to_datetime_call)
}

#[test]
fn to_wall_datetime() -> Result<(), Error> {
    replay("datetimeutil/to_wall_datetime", |call| {
        let (value, zone) = (
            decode_args(call, "value")?,
            decode_args(call, "in_timezone")?,
        );
        Ok(dtu::to_wall_datetime(&value, &zone).and_then(|d| encode_datetime(&d)))
    })
}

#[test]
fn to_datetime_process() -> Result<(), Error> {
    replay("datetimeutil/to_datetime_process", to_datetime_call)
}

#[test]
fn to_time_process() -> Result<(), Error> {
    replay("datetimeutil/to_time_process", to_time_call)
}

#[test]
fn to_duration_process() -> Result<(), Error> {
    replay("datetimeutil/to_duration_process", to_duration_call)
}

#[test]
fn datetime_method_process() -> Result<(), Error> {
    replay("datetimeutil/datetime_method_process", datetime_method_call)
}

fn to_datetime_call(call: &Call) -> Result<PyResult<Value>, Error> {
    {
        let (value, as_string, zone) = (
            decode_args(call, "date_input")?,
            decode_args(call, "as_string")?,
            decode_args(call, "in_timezone")?,
        );
        let to_naiv = decode_args(call, "to_naiv")?.truthy();
        let to_maxtime = decode_args(call, "to_maxtime")?.truthy();
        Ok(
            dtu::to_datetime(&value, &as_string, &zone, to_naiv, to_maxtime)
                .and_then(|r| formatted(r, encode_datetime)),
        )
    }
}

#[test]
fn to_time() -> Result<(), Error> {
    replay("datetimeutil/to_time", to_time_call)
}

fn to_time_call(call: &Call) -> Result<PyResult<Value>, Error> {
    {
        let (value, zone, as_string) = (
            decode_args(call, "value")?,
            decode_args(call, "in_timezone")?,
            decode_args(call, "as_string")?,
        );
        let to_naive = decode_args(call, "to_naive")?.truthy();
        Ok(dtu::to_time(&value, &zone, to_naive, &as_string)
            .and_then(|r| formatted(r, |t| Ok(encode_time(t)))))
    }
}

#[test]
fn to_duration() -> Result<(), Error> {
    replay("datetimeutil/to_duration", to_duration_call)
}

fn to_duration_call(call: &Call) -> Result<PyResult<Value>, Error> {
    let (value, as_string) = (
        decode_args(call, "input_value")?,
        decode_args(call, "as_string")?,
    );
    Ok(dtu::to_duration(&value, &as_string).and_then(|r| formatted(r, encode_duration)))
}

#[test]
fn to_duration_format() -> Result<(), Error> {
    replay("datetimeutil/to_duration_format", |call| {
        let (value, as_string) = (
            decode_args(call, "input_value")?,
            decode_args(call, "as_string")?,
        );
        Ok(dtu::to_duration(&value, &as_string).and_then(|r| formatted(r, encode_duration)))
    })
}

#[test]
fn to_timezone() -> Result<(), Error> {
    replay("datetimeutil/to_timezone", |call| {
        let offset = decode_args(call, "utc_offset")?;
        let location = decode_args(call, "location")?;
        let as_string = decode_args(call, "as_string")?.truthy();
        let date_time = decode_args(call, "date_time")?;
        Ok(dtu::to_timezone(&offset, &location, as_string, &date_time)
            .and_then(|r| formatted(r, |z| Ok(encode_zone(z)))))
    })
}

#[test]
fn compare_datetimes() -> Result<(), Error> {
    replay("datetimeutil/compare_datetimes", |call| {
        let (a, b, tolerance) = (
            datetime_arg(call, "dt1")?,
            datetime_arg(call, "dt2")?,
            decode_args(call, "tolerance")?,
        );
        Ok(dtu::compare_datetimes(&a, &b, &tolerance).map(|r| {
            map(vec![
                ("kind", s("comparison")),
                ("equal", Value::Bool(r.equal)),
                ("same_instant", Value::Bool(r.same_instant)),
                ("time_diff", int(r.time_diff)),
                ("timezone_diff", Value::Bool(r.timezone_diff)),
                ("dst_diff", Value::Bool(r.dst_diff)),
                ("approximately_equal", Value::Bool(r.approximately_equal)),
                ("ge", Value::Bool(r.ge())),
                ("gt", Value::Bool(r.gt())),
                ("le", Value::Bool(r.le())),
                ("lt", Value::Bool(r.lt())),
                ("repr", s(r.repr())),
            ])
        }))
    })
}

#[test]
fn hours_in_day() -> Result<(), Error> {
    replay("datetimeutil/hours_in_day", |call| {
        let dt = match call.arg("dt") {
            Ok(v) if !v.is_null() => Some(datetime_arg(call, "dt")?),
            _ => None,
        };
        Ok(dtu::hours_in_day(dt.as_ref()).map(int))
    })
}

#[test]
fn start_of_day() -> Result<(), Error> {
    replay("datetimeutil/start_of_day", |call| {
        let moment = datetime_arg(call, "moment")?;
        Ok(dtu::start_of_day(&moment).and_then(|d| encode_datetime(&d)))
    })
}

#[test]
fn to_iso_date() -> Result<(), Error> {
    replay("datetimeutil/to_iso_date", |call| {
        Ok(dtu::to_iso_date(&decode_args(call, "value")?).map(|d| encode_date(&d)))
    })
}

#[test]
fn to_aware_iso_datetime() -> Result<(), Error> {
    replay("datetimeutil/to_aware_iso_datetime", |call| {
        let value = decode_args(call, "value")?;
        let zone = call.arg("in_timezone")?.as_str()?.to_owned();
        Ok(dtu::to_aware_iso_datetime(&value, &zone).and_then(|d| encode_datetime(&d)))
    })
}

#[test]
fn duration_to_iso8601() -> Result<(), Error> {
    replay(
        "datetimeutil/duration_to_iso8601",
        |call| match decode_args(call, "duration")? {
            Input::Duration(d) => Ok(dtu::duration_to_iso8601(&d).map(s)),
            other => Err(err(format!("not a duration: {other:?}"))),
        },
    )
}

#[test]
fn parse_time_string() -> Result<(), Error> {
    replay("datetimeutil/parse_time_string", |call| {
        let text = call.arg("time_str")?.as_str()?.to_owned();
        Ok(dtu::parse_time_string(&text).map(|t| encode_time(&t)))
    })
}

#[test]
fn parse_iso_instant() -> Result<(), Error> {
    replay("datetimeutil/parse_iso_instant", |call| {
        let text = call.arg("value")?.as_str()?.to_owned();
        Ok(dtu::parse_iso_instant(&text)
            .and_then(|d| d.as_ref().map_or(Ok(Value::Null), encode_datetime)))
    })
}

#[test]
fn timezone_names() -> Result<(), Error> {
    replay("datetimeutil/timezone_names", |call| {
        let name = decode_args(call, "name")?;
        let text = match &name {
            Input::Str(s) => Some(s.clone()),
            _ => None,
        };
        let canonical = text.as_deref().map(dtu::canonicalize_tz_name);
        Ok(dtu::is_timezone_name(text.as_deref()).map(|is_name| {
            map(vec![
                ("canonical", opt_str(canonical)),
                ("is_name", Value::Bool(is_name)),
            ])
        }))
    })
}

#[test]
fn time_validate() -> Result<(), Error> {
    replay("datetimeutil/time_validate", |call| {
        Ok(dtu::time_validate(&decode_args(call, "value")?).map(|t| encode_time(&t)))
    })
}

#[test]
fn time_serialize() -> Result<(), Error> {
    replay("datetimeutil/time_serialize", |call| {
        match decode_args(call, "value")? {
            Input::None => Ok(dtu::time_serialize(None).map(s)),
            Input::Time(t) => Ok(dtu::time_serialize(Some(&t)).map(s)),
            other => Err(err(format!("not a time: {other:?}"))),
        }
    })
}

fn bool_arg(args: &[Input], i: usize) -> Option<bool> {
    args.get(i).map(Input::truthy)
}

#[test]
fn time_method() -> Result<(), Error> {
    replay("datetimeutil/time_method", |call| {
        let method = call.arg("method")?.as_str()?.to_owned();
        let args: Vec<Input> = call
            .arg("args")?
            .as_list()?
            .iter()
            .map(decode)
            .collect::<Result<_, _>>()?;
        let target = match decode_args(call, "value")? {
            Input::Time(t) => Some(t),
            _ => None,
        };
        let t = || target.clone().ok_or_else(|| err("no target"));
        let time = |r: PyResult<Time>| r.map(|t| encode_time(&t));
        Ok(match method.as_str() {
            "new" => time(dtu::time_new(
                &args[..args.len() - 1],
                &args[args.len() - 1],
            )),
            "parse" => match &args[0] {
                Input::Str(text) => time(dtu::eos_parse(text)),
                other => return Err(err(format!("parse of {other:?}"))),
            },
            "now" => time(dtu::eos_now(&args[0])),
            "repr" => Ok(s(dtu::eos_repr(&t()?).map_err(py)?)),
            "str" => dtu::time_serialize(Some(&t()?)).map(s),
            "eq" => dtu::eos_eq(&t()?, &args[0]).map(Value::Bool),
            "hash" => {
                let Input::Time(other) = &args[0] else {
                    return Err(err(format!("hash of {:?}", args[0])));
                };
                let (a, b) = (t()?, other);
                (|| {
                    Ok(Value::list([
                        Value::Bool(dtu::eos_eq(&a, &args[0])?),
                        Value::Bool(dtu::eos_hash_key(&a)? == dtu::eos_hash_key(b)?),
                    ]))
                })()
            }
            "to_utc" => time(dtu::eos_to_utc(&t()?)),
            "to_local" => time(dtu::eos_to_local(&t()?)),
            "is_naive" => Ok(Value::Bool(t()?.tz.is_none())),
            "is_aware" => Ok(Value::Bool(t()?.tz.is_some())),
            "in_timezone" => time(dtu::eos_in_timezone(&t()?, &args[0])),
            "replace_timezone" => time(dtu::eos_replace_timezone(&t()?, &args[0])),
            "format_user_friendly" => dtu::eos_format_user_friendly(
                &t()?,
                bool_arg(&args, 0).unwrap_or(false),
                bool_arg(&args, 1),
            )
            .map(s),
            other => return Err(err(format!("unknown method {other}"))),
        })
    })
}

fn units(desc: &Input) -> Result<Units, Error> {
    let Input::Dict(items) = desc else {
        return Err(err("units are not a dict"));
    };
    let mut u = Units::default();
    for (key, value) in items {
        let n = match value {
            Input::Int(i) => Num::Int(*i),
            Input::Float(f) => Num::Float(*f),
            _ => return Err(err("unit value")),
        };
        let whole = || match n {
            Num::Int(i) => Ok(i),
            Num::Float(_) => Err(err("float years or months")),
        };
        match key.as_str() {
            "years" => u.years = whole()?,
            "months" => u.months = whole()?,
            "weeks" => u.weeks = n,
            "days" => u.days = n,
            "hours" => u.hours = n,
            "minutes" => u.minutes = n,
            "seconds" => u.seconds = n,
            "microseconds" => u.microseconds = n,
            other => return Err(err(format!("unit {other}"))),
        }
    }
    Ok(u)
}

fn tz_arg(value: &Input) -> Result<TzArg, Error> {
    Ok(match value {
        Input::None => TzArg::Local,
        Input::Str(s) => TzArg::Name(s.clone()),
        Input::Zone(z) => TzArg::Tz(z.clone()),
        Input::Int(i) => TzArg::Hours(Num::Int(*i)),
        Input::Float(f) => TzArg::Hours(Num::Float(*f)),
        other => return Err(err(format!("zone argument {other:?}"))),
    })
}

fn dt_result(r: PyResult<DateTime>) -> PyResult<Value> {
    r.and_then(|d| encode_datetime(&d))
}

#[test]
fn datetime_method() -> Result<(), Error> {
    replay("datetimeutil/datetime_method", datetime_method_call)
}

#[test]
fn from_format() -> Result<(), Error> {
    replay("datetimeutil/from_format", |call| {
        let string = call.arg("string")?.as_str()?.to_owned();
        let fmt = call.arg("fmt")?.as_str()?.to_owned();
        Ok(dt_result(formatter::from_format(&string, &fmt)))
    })
}

#[test]
fn datetime_method_limits() -> Result<(), Error> {
    replay("datetimeutil/datetime_method_limits", datetime_method_call)
}

fn datetime_method_call(call: &Call) -> Result<PyResult<Value>, Error> {
    {
        let method = call.arg("method")?.as_str()?.to_owned();
        let args: Vec<Input> = call
            .arg("args")?
            .as_list()?
            .iter()
            .map(decode)
            .collect::<Result<_, _>>()?;
        let dt = datetime_arg(call, "value")?;
        let other_dt = || match args.first() {
            Some(Input::DateTime(d)) => Ok(d.clone()),
            _ => Err(err("argument is not a date-time")),
        };
        let text = || match args.first() {
            Some(Input::Str(t)) => Ok(t.clone()),
            _ => Err(err("argument is not a string")),
        };
        Ok(match method.as_str() {
            "add" => dt_result(dt.add(&units(&args[0])?)),
            "subtract" => dt_result(dt.subtract(&units(&args[0])?)),
            "plus" => match &args[0] {
                Input::Duration(d) => dt_result(dt.plus_duration(d)),
                _ => return Err(err("plus of a non-duration")),
            },
            "minus" => match &args[0] {
                Input::Duration(d) => dt_result(dt.minus_duration(d)),
                Input::DateTime(o) => dt.minus_datetime(o).and_then(|d| encode_duration(&d)),
                _ => return Err(err("minus of another type")),
            },
            "diff" => {
                let absolute = bool_arg(&args, 1).unwrap_or(true);
                dt.diff(&other_dt()?, absolute)
                    .and_then(|d| encode_duration(&d))
            }
            "eq" => dt.eq(&other_dt()?).map(Value::Bool),
            "lt" => dt
                .py_cmp(&other_dt()?)
                .map(|o| Value::Bool(o == std::cmp::Ordering::Less)),
            "str" => dt.str().map(s),
            "repr" => Ok(s(dt.repr())),
            "int_timestamp" => dt.int_timestamp().map(int),
            "float_timestamp" | "timestamp" => dt.float_timestamp().map(Value::Float),
            "timezone_name" => Ok(opt_str(dt.timezone_name())),
            "offset" => dt.offset().map(|o| o.map_or(Value::Null, int)),
            "start_of" => dt_result(dt.start_of(&text()?)),
            "end_of" => dt_result(dt.end_of(&text()?)),
            "in_timezone" => dt_result(dt.in_timezone(&tz_arg(&args[0])?)),
            "naive" => dt_result(Ok(dt.naive())),
            "to_iso8601_string" => dt.to_iso8601_string().map(s),
            "isoformat" => dt.isoformat('T').map(s),
            "is_dst" => dt.is_dst().map(Value::Bool),
            "utcoffset" => dt.utcoffset().and_then(encode_timedelta),
            "dst" => dt.dst().and_then(encode_timedelta),
            "tzname" => Ok(opt_str(dt.tzname())),
            "date" => Ok(encode_date(&dt.date())),
            "time" => Ok(encode_time(&dt.time())),
            "format" => formatter::format(Target::DateTime(&dt), &text()?).map(s),
            "next" | "previous" => {
                let day = match args.first() {
                    None | Some(Input::None) => None,
                    Some(Input::Int(i)) => Some(*i),
                    Some(other) => return Err(err(format!("day of week {other:?}"))),
                };
                let keep_time = bool_arg(&args, 1).unwrap_or(false);
                dt_result(if method == "next" {
                    dt.next(day, keep_time)
                } else {
                    dt.previous(day, keep_time)
                })
            }
            other => return Err(err(format!("unknown method {other}"))),
        })
    }
}

#[test]
fn operation_case() -> Result<(), Error> {
    replay("datetimeutil/operation", |call| {
        let op = call.arg("op")?.as_str()?.to_owned();
        let args: Vec<Input> = call
            .arg("args")?
            .as_list()?
            .iter()
            .map(decode)
            .collect::<Result<_, _>>()?;
        Ok(lookup(
            operation(&decode_args(call, "value")?, &op, &args)?,
            &op,
        ))
    })
}

/// A method `op` the value does not have, as the recorder writes it: the target records
/// the `AttributeError` of its own lookup as `{"kind": "no_attribute", "message": ...}`
/// (the harness takes an `AttributeError` raised in a target for a mistake of the
/// target). Any other error, also an `AttributeError` of another name, stays an exception.
fn lookup(outcome: PyResult<Value>, op: &str) -> PyResult<Value> {
    match outcome {
        Err(e)
            if e.kind == Kind::AttributeError
                && e.cause.is_none()
                && e.message
                    .ends_with(&format!(" object has no attribute '{op}'")) =>
        {
            Ok(map(vec![
                ("kind", s("no_attribute")),
                ("message", s(e.message)),
            ]))
        }
        other => other,
    }
}

fn number(value: &Input) -> Result<Num, Error> {
    match value {
        Input::Int(k) => Ok(Num::Int(*k)),
        Input::Float(f) => Ok(Num::Float(*f)),
        other => Err(err(format!("not a number: {other:?}"))),
    }
}

fn std_hash(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}

fn kwargs(value: &Input) -> Result<BTreeMap<String, Input>, Error> {
    match value {
        Input::Dict(items) => Ok(items.iter().cloned().collect()),
        other => Err(err(format!("not keyword arguments: {other:?}"))),
    }
}

fn whole(value: Option<&Input>) -> Result<Option<i64>, Error> {
    match value {
        None => Ok(None),
        Some(Input::Int(k)) => Ok(Some(*k)),
        Some(other) => Err(err(format!("not an int: {other:?}"))),
    }
}

/// The `operation` target of the recorder.
fn operation(value: &Input, op: &str, args: &[Input]) -> Result<PyResult<Value>, Error> {
    let text = || match args.first() {
        Some(Input::Str(t)) => Ok(t.clone()),
        _ => Err(err("argument is not a string")),
    };
    let date = |r: PyResult<Date>| r.map(|d| encode_date(&d));
    let time = |r: PyResult<Time>| r.map(|t| encode_time(&t));
    let dur = |r: PyResult<Duration>| r.and_then(|d| encode_duration(&d));
    let first = || args.first().ok_or_else(|| err("no argument"));
    let num_kw =
        |kw: &BTreeMap<String, Input>, key: &str| kw.get(key).map_or(Ok(Num::ZERO), number);
    Ok(match (value, op) {
        (Input::DateTime(dt), "strftime") => dt.strftime(&text()?).map(s),
        (Input::Date(d), "strftime") => d.strftime(&text()?).map(s),
        (Input::Time(t), "strftime") => t.strftime(&text()?).map(s),
        (Input::DateTime(dt), "hash") => {
            let Input::DateTime(o) = first()? else {
                return Err(err("hash of a non-date-time"));
            };
            (|| {
                let same = dt.hash_key()? == o.hash_key()?;
                Ok(Value::list([Value::Bool(dt.eq(o)?), Value::Bool(same)]))
            })()
        }
        (Input::DateTime(dt), m) if m.starts_with("to_") => match m {
            "to_time_string" => dt.to_time_string(),
            "to_datetime_string" => dt.to_datetime_string(),
            "to_day_datetime_string" => dt.to_day_datetime_string(),
            "to_atom_string" => dt.to_atom_string(),
            "to_w3c_string" => dt.to_w3c_string(),
            "to_cookie_string" => dt.to_cookie_string(),
            "to_rfc822_string" => dt.to_rfc822_string(),
            "to_rfc850_string" => dt.to_rfc850_string(),
            "to_rfc1036_string" => dt.to_rfc1036_string(),
            "to_rfc1123_string" => dt.to_rfc1123_string(),
            "to_rfc2822_string" => dt.to_rfc2822_string(),
            "to_rss_string" => dt.to_rss_string(),
            "to_rfc3339_string" => dt.to_rfc3339_string(),
            "to_date_string" => dt.to_date_string(),
            "to_formatted_date_string" => dt.to_formatted_date_string(),
            other => return Err(err(format!("unknown method {other}"))),
        }
        .map(s),
        (Input::Date(d), "add" | "subtract") => {
            let kw = kwargs(first()?)?;
            let (years, months) = (
                whole(kw.get("years"))?.unwrap_or(0),
                whole(kw.get("months"))?.unwrap_or(0),
            );
            let (weeks, days) = (num_kw(&kw, "weeks")?, num_kw(&kw, "days")?);
            date(if op == "add" {
                d.add(years, months, weeks, days)
            } else {
                d.subtract(years, months, weeks, days)
            })
        }
        (Input::Date(d), "plus") => match first()? {
            Input::Duration(x) => date(d.plus(x)),
            other => return Err(err(format!("date plus {other:?}"))),
        },
        (Input::Date(d), "minus") => match first()? {
            Input::Duration(x) => date(d.minus(x)),
            Input::Date(o) => dur(d.minus_date(o)),
            other => return Err(err(format!("date minus {other:?}"))),
        },
        (Input::Date(d), "diff" | "eq" | "lt" | "hash") => {
            let Input::Date(o) = first()? else {
                return Err(err("not a date"));
            };
            match op {
                "diff" => dur(d.diff(o, bool_arg(args, 1).unwrap_or(true))),
                "eq" => Ok(Value::Bool(d == o)),
                "lt" => Ok(Value::Bool(d < o)),
                _ => Ok(Value::list([
                    Value::Bool(d == o),
                    Value::Bool(std_hash(d) == std_hash(o)),
                ])),
            }
        }
        (Input::Date(d), "replace") => {
            let kw = kwargs(first()?)?;
            date(d.replace(
                whole(kw.get("year"))?,
                whole(kw.get("month"))?,
                whole(kw.get("day"))?,
            ))
        }
        (Input::Date(d), "to_date_string") => d.to_date_string().map(s),
        (Input::Date(d), "to_formatted_date_string") => d.to_formatted_date_string().map(s),
        (Input::Date(d), "weekday") => Ok(int(i64::from(d.weekday()))),
        (Input::Date(d), "isoweekday") => Ok(int(i64::from(d.isoweekday()))),
        (Input::Date(d), "toordinal") => Ok(int(d.toordinal())),
        (Input::Time(t), "add" | "subtract") => {
            let kw = kwargs(first()?)?;
            let parts = (
                num_kw(&kw, "hours")?,
                num_kw(&kw, "minutes")?,
                num_kw(&kw, "seconds")?,
                num_kw(&kw, "microseconds")?,
            );
            time(if op == "add" {
                t.add(parts.0, parts.1, parts.2, parts.3)
            } else {
                t.subtract(parts.0, parts.1, parts.2, parts.3)
            })
        }
        (Input::Time(t), "plus") => match first()? {
            Input::Duration(x) => time(t.plus(x)),
            other => return Err(err(format!("time plus {other:?}"))),
        },
        (Input::Time(t), "minus") => match first()? {
            Input::Duration(x) => time(t.minus(x)),
            Input::Time(o) => dur(t.minus_time(o)),
            other => return Err(err(format!("time minus {other:?}"))),
        },
        (Input::Time(t), "lt") => match first()? {
            Input::Time(o) => t
                .py_cmp(o)
                .map(|o| Value::Bool(o == std::cmp::Ordering::Less)),
            other => return Err(err(format!("time lt {other:?}"))),
        },
        (Input::Duration(d), "plus") => match first()? {
            Input::Duration(o) => dur(d.plus(o)),
            other => return Err(err(format!("duration plus {other:?}"))),
        },
        (Input::Duration(d), "mul") => dur(d.mul(number(first()?)?)),
        (Input::Duration(d), "truediv") => match first()? {
            Input::Duration(o) => d.truediv_duration(o).map(Value::Float),
            n => dur(d.truediv(number(n)?)),
        },
        (Input::Duration(d), "floordiv") => match first()? {
            Input::Duration(o) => match d.floordiv_duration(o) {
                Ok(q) => Ok(i64::try_from(q).map_or_else(
                    |_| map(vec![("kind", s("bigint")), ("text", s(q.to_string()))]),
                    int,
                )),
                Err(e) => Err(e),
            },
            Input::Int(k) => dur(d.floordiv(*k)),
            other => return Err(err(format!("floordiv by {other:?}"))),
        },
        (Input::Duration(d), "in_words") => Ok(s(d.in_words())),
        (Input::Duration(d), "total_seconds") => Ok(Value::Float(d.total_seconds())),
        (Input::Duration(d), m) if m.starts_with("in_") => match m {
            "in_years" => d.in_years(),
            "in_months" => d.in_months(),
            "in_weeks" => d.in_weeks(),
            "in_days" => d.in_days(),
            "in_hours" => d.in_hours(),
            "in_minutes" => d.in_minutes(),
            "in_seconds" => d.in_seconds(),
            other => return Err(err(format!("unknown method {other}"))),
        }
        .map(int),
        (other, op) => return Err(err(format!("unknown operation {op} of {other:?}"))),
    })
}

/// `wall // 1_000_000` etc.: Python floor division of microseconds.
fn floor_s(us: i64) -> i64 {
    eos_time::pyint::floor_div(us, 1_000_000)
}

#[test]
fn zone_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("datetimeutil/zone_sweep")?.calls {
        let (ctx, _files) = context(call)?;
        let zones: Vec<String> = call
            .arg("zones")?
            .as_list()?
            .iter()
            .map(|z| z.as_str().map(str::to_owned))
            .collect::<Result<_, _>>()?;
        let epoch = call.arg("epoch_s")?.as_array()?;
        let walls = call.arg("walls")?.as_array()?;
        let (epoch_cols, wall_cols) = (epoch.shape()[1], walls.shape()[1]);
        let (epoch, walls) = (epoch.to_i64()?, walls.to_i64()?);
        let mut cols: Vec<Vec<i64>> = vec![Vec::new(); 10];
        let outcome = with_context(ctx, || -> PyResult<()> {
            for (row, zone) in zones.iter().enumerate() {
                let tz = tz::timezone(zone)?;
                for &t in &epoch[row * epoch_cols..(row + 1) * epoch_cols] {
                    let dt = dtu::from_timestamp(Num::Int(t), &TzArg::Tz(tz.clone()))?;
                    cols[0].push(floor_s(wall_us(&dt.n)));
                    cols[1].push(i64::from(dt.fold));
                    cols[2].push(floor_s(dt.utcoffset()?.map_or(0, |o| us(&o))));
                    cols[3].push(floor_s(dt.dst()?.map_or(0, |o| us(&o))));
                }
                for &w in &walls[row * wall_cols..(row + 1) * wall_cols] {
                    let n = utc_from_timestamp(Num::Int(w))?;
                    for (column, fold) in [(4, 1), (7, 0)] {
                        let dt = DateTime::create(
                            n.year,
                            i64::from(n.month),
                            i64::from(n.day),
                            i64::from(n.hour),
                            i64::from(n.minute),
                            i64::from(n.second),
                            0,
                            Some(&TzArg::Tz(tz.clone())),
                            fold,
                            false,
                            DtClass::Pendulum,
                        )?;
                        cols[column].push(dt.int_timestamp()?);
                        cols[column + 1].push(floor_s(wall_us(&dt.n)));
                        cols[column + 2].push(i64::from(dt.fold));
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = outcome {
            report.add(check(call, Err(e)));
            continue;
        }
        let rows = zones.len();
        let array = |i: usize, dtype: DType| -> Value {
            let shape = [rows, cols[i].len() / rows.max(1)];
            match dtype {
                DType::I64 => Value::Array(Array::from_i64(&shape, &cols[i])),
                DType::I32 => {
                    let v: Vec<i32> = cols[i]
                        .iter()
                        .map(|&x| i32::try_from(x).unwrap_or(i32::MAX))
                        .collect();
                    Value::Array(Array::from_i32(&shape, &v))
                }
                _ => {
                    let bytes: Vec<u8> = cols[i].iter().map(|&x| x.to_le_bytes()[0]).collect();
                    Value::Array(Array::from_bytes(DType::I8, &shape, bytes).expect("int8 array"))
                }
            }
        };
        let names = [
            ("wall", DType::I64),
            ("fold", DType::I8),
            ("offset", DType::I32),
            ("dst", DType::I32),
            ("create_ts", DType::I64),
            ("create_wall", DType::I64),
            ("create_fold", DType::I8),
            ("create0_ts", DType::I64),
            ("create0_wall", DType::I64),
            ("create0_fold", DType::I8),
        ];
        let result = Value::map(
            names
                .iter()
                .enumerate()
                .map(|(i, (name, dtype))| (*name, array(i, *dtype))),
        );
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn location_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("datetimeutil/location_sweep")?.calls {
        let (ctx, _files) = context(call)?;
        let lat = call.arg("lat")?.as_array()?.to_f64()?;
        let lon = call.arg("lon")?.as_array()?.to_f64()?;
        let mut names: Vec<String> = Vec::new();
        let mut index: Vec<i32> = Vec::new();
        let mut errors = Map::new();
        let outcome = with_context(ctx, || -> PyResult<()> {
            for (i, (&a, &b)) in lat.iter().zip(&lon).enumerate() {
                let location = Input::Tuple(vec![Input::Float(a), Input::Float(b)]);
                match dtu::to_timezone(&Input::None, &location, true, &Input::None) {
                    Ok(Formatted::Text(name)) => {
                        let at = names.iter().position(|n| *n == name).unwrap_or_else(|| {
                            names.push(name);
                            names.len() - 1
                        });
                        index.push(i32::try_from(at).unwrap_or(i32::MAX));
                    }
                    Ok(Formatted::Value(_)) => unreachable!("as_string is True"),
                    Err(e) if e.is_value_error() => {
                        errors.insert(i.to_string(), s(e.message));
                        index.push(-1);
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        });
        if let Err(e) = outcome {
            report.add(check(call, Err(e)));
            continue;
        }
        let result = map(vec![
            (
                "names",
                Value::List(names.into_iter().map(Value::Str).collect()),
            ),
            (
                "index",
                Value::Array(Array::from_i32(&[index.len()], &index)),
            ),
            ("errors", Value::Map(errors)),
        ]);
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------- reference tables

/// Every `char` (Python's code points without the surrogates).
fn all_chars() -> impl Iterator<Item = char> {
    (0..=0x10_FFFF).filter_map(char::from_u32)
}

/// The code points `predicate` holds for, as closed ranges.
fn char_ranges(predicate: fn(char) -> bool) -> Value {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for c in all_chars().filter(|c| predicate(*c)) {
        let code = c as u32;
        match out.last_mut() {
            Some((_, end)) if *end + 1 == code => *end = code,
            _ => out.push((code, code)),
        }
    }
    Value::List(
        out.into_iter()
            .map(|(a, b)| Value::List(vec![int(a.into()), int(b.into())]))
            .collect(),
    )
}

/// Every character `convert` changes, with the result.
fn changed(convert: fn(&str) -> String) -> Value {
    Value::Map(
        all_chars()
            .filter_map(|c| {
                let text = c.to_string();
                let converted = convert(&text);
                (converted != text).then(|| (text, s(converted)))
            })
            .collect(),
    )
}

/// The `re.IGNORECASE` matches of each character of `text` and of the classes in `text`.
fn ignorecase(text: &str) -> Value {
    const CLASSES: [&str; 6] = ["[a-z]", "[A-Z]", "[a-zA-Z_]", "[^a-z]", "[k]", "[s-t]"];
    let patterns = text
        .chars()
        .map(String::from)
        .chain(CLASSES.map(String::from));
    Value::Map(
        patterns
            .filter_map(|pattern| {
                // A pattern the port refuses shows its error, which the comparison fails.
                let found: String = match pyre::compile(&pattern, false, true) {
                    Ok(regex) => regex.find_iter(text).map(|m| m.as_str()).collect(),
                    Err(e) => e.message,
                };
                (found != pattern).then(|| (pattern, s(found)))
            })
            .collect(),
    )
}

/// Constants and Unicode tables the crate carries, against Python's own.
#[test]
fn reference_table() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("datetimeutil/reference_table")?.calls {
        let name = call.arg("name")?.as_str()?;
        let table = match name {
            "TZPATH" => s(eos_time::tzdb::DEFAULT_TZPATH),
            "tzdata" => s(eos_time::TZDATA_PACKAGE_VERSION),
            "isspace" => char_ranges(pystr::is_space),
            "isdigit" => char_ranges(pystr::is_digit),
            "isalpha" => char_ranges(pystr::is_alpha),
            "isprintable" => char_ranges(pystr::is_printable),
            "decimal" => Value::Map(
                all_chars()
                    .filter_map(|c| pystr::decimal_value(c).map(|v| (c.to_string(), int(v.into()))))
                    .collect(),
            ),
            "upper" => changed(pystr::upper),
            "lower" => changed(pystr::lower),
            "ignorecase" => ignorecase(call.arg("text")?.as_str()?),
            other => return Err(err(format!("unknown table {other}"))),
        };
        report.add(check(call, Ok(table)));
    }
    report.finish();
    Ok(())
}
