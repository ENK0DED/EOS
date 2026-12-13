//! Decoding, encoding and replay helpers of the golden cases of eos-pandas-time.

#![allow(dead_code, unused_imports)] // each test file uses some of them and their re-exports

pub use eos_pandas_time::error::{PdError, PdResult};
pub use eos_pandas_time::offsets::{self, Offset};
pub use eos_pandas_time::timedelta::{PyNum, TdInput, Timedelta};
pub use eos_pandas_time::timestamp::{
    self, AmbiguousArg, CmpOp, NewArgs, NonexistentArg, Number, PyDateTime, RoundTo, Timespec,
    Timestamp, TsInput,
};
pub use eos_pandas_time::unit::{NAT, Reso};
pub use eos_pandas_time::zone::{self, TzArg, Zone};
pub use eos_parity::{Call, Case, Error, Map, Report, Value};
pub use eos_time::calendar::{EPOCH_ORDINAL, ymd_to_ordinal};
pub use eos_time::context::{Clock, Context, Environ, with_context};
pub use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive};
pub use eos_time::pyint::BigInt;
pub use eos_time::timedelta::TimeDelta;
pub use eos_time::tz::{self, Tz, ZoneClass};
pub use eos_time::tzdb::TzSource;

/// The clock when the modelled process started (`START` of the recorder).
pub const START: i64 = 1_718_446_830_123_456;

// ---------------------------------------------------------------- values

/// A decoded argument.
#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub enum Arg {
    None,
    Bool(bool),
    Int(i64),
    Big(String),
    Float(f64),
    Str(String),
    List(Vec<Arg>),
    Dict(Vec<(String, Arg)>),
    NoInput,
    NaT,
    Ts(Timestamp),
    Td(Timedelta),
    Offset(Offset),
    DateTime(DateTime),
    Date(Date),
    Zone(Zone),
    Delta(TimeDelta),
}

pub fn err(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

pub fn opt<'a>(map: &'a Map, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

pub fn decode_tz(desc: &Value) -> Result<Option<Tz>, Error> {
    if desc.is_null() {
        return Ok(None);
    }
    let py = |e: eos_time::error::PyError| err(format!("zone: {e}"));
    Ok(Some(match desc.get("type")?.as_str()? {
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
        "TzInfo" => {
            let seconds = i32::try_from(desc.get("seconds")?.as_i64()?)
                .map_err(|_| err("TzInfo seconds beyond i32"))?;
            let zone = tz::core_tz(seconds).map_err(py)?;
            match (opt(desc.as_map()?, "object"), zone) {
                // One object for every descriptor of a call with this `object` (the
                // `_resolve` of the recorder); `TzInfo(0)` is the singleton anyway.
                (Some(k), Tz::Core(c)) if c.id != 0 => {
                    let k = u64::try_from(k.as_i64()?).map_err(|_| err("object below 0"))?;
                    Tz::Core(tz::CoreTz {
                        seconds,
                        id: u64::MAX - k,
                    })
                }
                (_, zone) => zone,
            }
        }
        other => return Err(err(format!("unknown zone {other}"))),
    }))
}

/// The resolution of a raw descriptor.
pub fn raw_reso(desc: &Value) -> Result<Reso, Error> {
    let unit = desc.get("unit")?.as_str()?;
    Reso::from_abbrev(unit).ok_or_else(|| err(format!("unknown unit {unit}")))
}

pub fn fields(value: &Value) -> Result<Vec<i64>, Error> {
    let mut out: Vec<i64> = value
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    out.resize(7.max(out.len()), 0);
    Ok(out)
}

/// The Rust value of a descriptor; the inner error is an exception of the port.
pub fn decode(desc: &Value) -> Result<PdResult<Arg>, Error> {
    Ok(Ok(match desc {
        Value::Null => Arg::None,
        Value::Bool(b) => Arg::Bool(*b),
        Value::Int(i) => Arg::Int(*i),
        Value::Float(f) => Arg::Float(*f),
        Value::Str(s) => Arg::Str(s.clone()),
        Value::List(items) => {
            let mut out = Vec::new();
            for item in items {
                match decode(item)? {
                    Ok(v) => out.push(v),
                    Err(e) => return Ok(Err(e)),
                }
            }
            Arg::List(out)
        }
        Value::Map(map) if !map.contains_key("kind") => {
            let mut out = Vec::new();
            for (k, v) in map {
                match decode(v)? {
                    Ok(v) => out.push((k.clone(), v)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            Arg::Dict(out)
        }
        Value::Map(map) => match desc.get("kind")?.as_str()? {
            "NaT" => Arg::NaT,
            "no_input" => Arg::NoInput,
            "bigint" => Arg::Big(desc.get("text")?.as_str()?.to_owned()),
            "zone" => match decode_tz(desc.get("tz")?)? {
                Some(t) => Arg::Zone(Zone::Py(t)),
                None => Arg::None,
            },
            "datetime" => {
                let class = match desc.get("class")?.as_str()? {
                    "stdlib" => DtClass::Stdlib,
                    "pendulum" => DtClass::Pendulum,
                    _ => DtClass::Pydantic,
                };
                let f = fields(desc.get("fields")?)?;
                let n = Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6])
                    .map_err(|e| err(format!("datetime: {e}")))?;
                let fold = opt(map, "fold")
                    .map(Value::as_i64)
                    .transpose()?
                    .unwrap_or(0);
                let tz = match map.get("tz") {
                    Some(t) => decode_tz(t)?,
                    None => None,
                };
                Arg::DateTime(DateTime::new(
                    n,
                    u8::try_from(fold).map_err(|_| err("fold"))?,
                    tz,
                    class,
                ))
            }
            "date" => {
                let f = fields(desc.get("fields")?)?;
                Arg::Date(
                    Date::new(f[0], f[1], f[2], DateClass::Stdlib)
                        .map_err(|e| err(format!("date: {e}")))?,
                )
            }
            "duration" => {
                let get = |k: &str| {
                    opt(map, k)
                        .map(Value::as_i64)
                        .transpose()
                        .map(|v| v.unwrap_or(0))
                };
                let us = (i128::from(get("days")?) * 86_400 + i128::from(get("seconds")?))
                    * 1_000_000
                    + i128::from(get("microseconds")?);
                Arg::Delta(
                    TimeDelta::from_microseconds(us).map_err(|e| err(format!("duration: {e}")))?,
                )
            }
            "Timestamp" => {
                let input = match decode(desc.get("input")?)? {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let kwargs = match decode(map.get("kwargs").unwrap_or(&Value::Null))? {
                    Ok(Arg::Dict(d)) => d,
                    Ok(_) => Vec::new(),
                    Err(e) => return Ok(Err(e)),
                };
                let made =
                    new_timestamp(&input, &kwargs).and_then(|ts| match (ts, opt(map, "as_unit")) {
                        (Some(ts), Some(unit)) => {
                            ts.as_unit(unit.as_str().unwrap_or(""), true).map(Some)
                        }
                        (ts, _) => Ok(ts),
                    });
                match made {
                    Ok(Some(ts)) => Arg::Ts(ts),
                    Ok(None) => Arg::NaT,
                    Err(e) => return Ok(Err(e)),
                }
            }
            "Timedelta" => {
                let kwargs = match decode(map.get("kwargs").unwrap_or(&Value::Null))? {
                    Ok(Arg::Dict(d)) => d,
                    Ok(_) => Vec::new(),
                    Err(e) => return Ok(Err(e)),
                };
                let input = match map.get("input") {
                    Some(v) => match decode(v)? {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    },
                    None => Arg::NoInput,
                };
                let unit = opt(map, "unit").map(Value::as_str).transpose()?;
                match new_timedelta(&input, unit, &kwargs) {
                    Ok(Some(td)) => Arg::Td(td),
                    Ok(None) => Arg::NaT,
                    Err(e) => return Ok(Err(e)),
                }
            }
            "RawTimestamp" => {
                let reso = raw_reso(desc)?;
                let zone = match decode(map.get("tz").unwrap_or(&Value::Null))? {
                    Ok(Arg::Zone(z)) => Some(z),
                    Ok(Arg::Str(key)) => match zone::maybe_get_tz(&TzArg::Str(key)) {
                        Ok(z) => z,
                        Err(e) => return Ok(Err(e)),
                    },
                    Ok(Arg::None) => None,
                    Ok(other) => return Err(err(format!("raw timestamp zone {other:?}"))),
                    Err(e) => return Ok(Err(e)),
                };
                match Timestamp::from_value_and_reso(
                    desc.get("value")?.as_i64()?,
                    reso,
                    zone.as_ref(),
                ) {
                    Ok(Some(ts)) => Arg::Ts(ts),
                    Ok(None) => Arg::NaT,
                    Err(e) => return Ok(Err(e)),
                }
            }
            "RawTimedelta" => {
                match Timedelta::from_value_and_reso(desc.get("value")?.as_i64()?, raw_reso(desc)?)
                {
                    Ok(td) => Arg::Td(td),
                    Err(e) => return Ok(Err(e)),
                }
            }
            "offset" => match offsets::to_offset(desc.get("freq")?.as_str()?) {
                Ok(o) => Arg::Offset(o),
                Err(e) => return Ok(Err(e)),
            },
            // `pd.offsets.Day(n)`, for counts `to_offset` refuses.
            "Day" => Arg::Offset(Offset::Day(desc.get("n")?.as_i64()?)),
            "DateOffset" => Arg::Offset(Offset::DateOffset {
                n: opt(map, "n").map(Value::as_i64).transpose()?.unwrap_or(1),
                days: desc.get("days")?.as_i64()?,
            }),
            other => return Err(err(format!("unknown descriptor {other}"))),
        },
        other => return Err(err(format!("unexpected value {other:?}"))),
    }))
}

pub fn tz_arg(arg: &Arg) -> PdResult<TzArg> {
    Ok(match arg {
        Arg::None => TzArg::None,
        Arg::Str(s) => TzArg::Str(s.clone()),
        Arg::Int(i) => TzArg::Int(*i),
        Arg::Zone(z) => TzArg::Zone(z.clone()),
        other => return Err(PdError::type_error(format!("not a zone: {other:?}"))),
    })
}

pub fn ts_input(arg: &Arg) -> PdResult<TsInput> {
    Ok(match arg {
        Arg::Str(s) => TsInput::Str(s.clone()),
        Arg::Int(i) => TsInput::Int(*i),
        Arg::Float(f) => TsInput::Float(*f),
        Arg::DateTime(dt) => TsInput::DateTime(PyDateTime { dt: dt.clone() }),
        Arg::Date(d) => TsInput::Date(*d),
        Arg::Ts(t) => TsInput::Timestamp(t.clone()),
        Arg::None | Arg::NaT => TsInput::Null,
        other => {
            return Err(PdError::type_error(format!(
                "not a timestamp input: {other:?}"
            )));
        }
    })
}

pub fn kwarg<'a>(kwargs: &'a [(String, Arg)], name: &str) -> Option<&'a Arg> {
    kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

pub fn new_timestamp(input: &Arg, kwargs: &[(String, Arg)]) -> PdResult<Option<Timestamp>> {
    let int = |a: Option<&Arg>| match a {
        Some(Arg::Int(i)) => Some(*i),
        _ => None,
    };
    let args = NewArgs {
        tz: kwarg(kwargs, "tz").map(tz_arg).transpose()?,
        unit: match kwarg(kwargs, "unit") {
            Some(Arg::Str(s)) => Some(s.clone()),
            _ => None,
        },
        nanosecond: int(kwarg(kwargs, "nanosecond")),
        fold: int(kwarg(kwargs, "fold")),
    };
    Timestamp::new(&ts_input(input)?, &args)
}

pub fn py_num(arg: &Arg) -> PdResult<PyNum> {
    Ok(match arg {
        Arg::Int(i) => PyNum::int(*i),
        Arg::Bool(_) => PyNum::Other("<class 'bool'>".to_owned()),
        Arg::Float(f) => PyNum::Float(*f),
        Arg::Big(text) => PyNum::Int(eos_time::pystr::int(text)?),
        other => {
            return Err(PdError::type_error(format!(
                "Invalid type {other:?}. Must be int or float."
            )));
        }
    })
}

pub fn new_timedelta(
    input: &Arg,
    unit: Option<&str>,
    kwargs: &[(String, Arg)],
) -> PdResult<Option<Timedelta>> {
    let td_input = match input {
        Arg::NoInput => TdInput::Kwargs(
            kwargs
                .iter()
                .map(|(k, v)| Ok((k.clone(), py_num(v)?)))
                .collect::<PdResult<_>>()?,
        ),
        Arg::Str(s) => TdInput::Str(s.clone()),
        Arg::Int(i) => TdInput::Int(*i),
        Arg::Float(f) => TdInput::Float(*f),
        Arg::Delta(d) => TdInput::PyTimedelta(*d),
        Arg::Td(t) => TdInput::Timedelta(t.clone()),
        Arg::Offset(o) => return Timedelta::from_offset(o).map(Some),
        Arg::None | Arg::NaT => TdInput::Null,
        other => {
            return Err(PdError::type_error(format!(
                "not a timedelta input: {other:?}"
            )));
        }
    };
    Timedelta::new(&td_input, unit)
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

pub fn raised(e: &PdError) -> Value {
    let mut entries = vec![("type", s(e.class)), ("message", s(e.message.clone()))];
    if let Some(cause) = &e.cause {
        entries.push(("cause", raised(cause)));
    }
    map(entries)
}

pub fn safe(r: PdResult<Value>) -> Value {
    match r {
        Ok(v) => v,
        Err(e) => map(vec![("raises", raised(&e))]),
    }
}

pub fn encode_tz_desc(zone: Option<&Zone>) -> Value {
    match zone {
        None => Value::Null,
        Some(Zone::DateutilOffset(d)) => map(vec![
            ("type", s("tzoffset")),
            ("name", d.name.clone().map_or(Value::Null, s)),
            ("offset", int(d.offset)),
        ]),
        Some(Zone::Py(Tz::Zone(z))) => {
            let kind = if z.class == ZoneClass::Pendulum {
                "Timezone"
            } else {
                "ZoneInfo"
            };
            map(vec![
                ("type", s(kind)),
                ("key", z.key.as_deref().map_or(Value::Null, s)),
            ])
        }
        Some(Zone::Py(Tz::Fixed(f))) => map(vec![
            ("type", s("FixedTimezone")),
            ("offset", int(f.offset)),
            ("name", s(f.name.clone())),
        ]),
        Some(Zone::Py(Tz::Std(t))) => map(vec![
            ("type", s("timezone")),
            ("offset_us", int(us(&t.offset))),
            ("name", s(t.default_name())),
            ("utc_singleton", Value::Bool(t.id == 0)),
        ]),
        Some(Zone::Py(Tz::Core(c))) => map(vec![
            ("type", s("TzInfo")),
            ("seconds", int(i64::from(c.seconds))),
        ]),
    }
}

pub fn encode_duration(td: &TimeDelta) -> Value {
    map(vec![
        ("kind", s("duration")),
        ("class", s("timedelta")),
        ("days", int(td.days())),
        ("seconds", int(td.seconds())),
        ("microseconds", int(td.microseconds())),
    ])
}

pub fn wall_us(n: &Naive) -> i64 {
    let days = ymd_to_ordinal(n.year, n.month, n.day) - EPOCH_ORDINAL;
    ((days * 86400 + i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second))
        * 1_000_000)
        + i64::from(n.microsecond)
}

pub fn encode_pydatetime(n: &Naive, fold: u8, zone: Option<&Zone>) -> PdResult<Value> {
    let mut entries = vec![
        ("kind", s("datetime")),
        ("class", s("stdlib")),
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
        ("fold", int(i64::from(fold))),
        ("tz", encode_tz_desc(zone)),
    ];
    if let Some(zone) = zone {
        let offset = zone.utcoffset(n, fold)?;
        entries.push(("offset_us", int(us(&offset))));
        entries.push(("epoch_us", int(wall_us(n) - us(&offset))));
        entries.push(("tzname", zone.tzname(n, fold).map_or(Value::Null, s)));
        entries.push((
            "dst_us",
            zone.dst(n, fold)?.map_or(Value::Null, |d| int(us(&d))),
        ));
    }
    Ok(map(entries))
}

pub fn encode_ts(ts: Option<&Timestamp>) -> Value {
    let Some(ts) = ts else {
        return map(vec![("kind", s("NaT"))]);
    };
    map(vec![
        ("kind", s("Timestamp")),
        ("value", int(ts.value())),
        ("unit", s(ts.unit())),
        ("tz", encode_tz_desc(ts.tz())),
        ("fold", int(i64::from(ts.fold()))),
        (
            "fields",
            Value::list([
                ts.year(),
                i64::from(ts.month()),
                i64::from(ts.day()),
                i64::from(ts.hour()),
                i64::from(ts.minute()),
                i64::from(ts.second()),
                i64::from(ts.microsecond()),
                i64::from(ts.nanosecond()),
            ]),
        ),
        ("weekday", int(ts.weekday())),
        ("repr", safe(ts.repr().map(s))),
        ("str", safe(ts.str().map(s))),
        (
            "isoformat",
            safe(ts.isoformat_with('T', Timespec::Auto).map(s)),
        ),
        ("timestamp", Value::Float(ts.timestamp())),
        (
            "utcoffset",
            safe(
                ts.utcoffset()
                    .map(|o| o.as_ref().map_or(Value::Null, encode_duration)),
            ),
        ),
    ])
}

pub fn encode_td(td: Option<&Timedelta>) -> Value {
    let Some(td) = td else {
        return map(vec![("kind", s("NaT"))]);
    };
    let c = td.components();
    map(vec![
        ("kind", s("Timedelta")),
        ("value", int(td.value())),
        ("unit", s(td.unit())),
        (
            "components",
            Value::list([
                c.days,
                i64::from(c.hours),
                i64::from(c.minutes),
                i64::from(c.seconds),
                i64::from(c.milliseconds),
                i64::from(c.microseconds),
                i64::from(c.nanoseconds),
            ]),
        ),
        ("days", int(td.days())),
        ("seconds", int(td.seconds())),
        ("microseconds", int(td.microseconds())),
        ("nanoseconds", int(td.nanoseconds())),
        ("repr", s(td.repr())),
        ("str", s(td.str())),
        ("isoformat", s(td.isoformat())),
        ("total_seconds", Value::Float(td.total_seconds())),
        ("ns", safe(td.value_ns().map(int))),
    ])
}

pub fn encode_offset(o: &Offset) -> Value {
    let class = match o {
        Offset::Tick(unit, _) => unit.name(),
        Offset::Day(_) => "Day",
        Offset::DateOffset { .. } => "DateOffset",
    };
    map(vec![
        ("kind", s("offset")),
        ("class", s(class)),
        ("n", int(o.n())),
        ("repr", s(o.repr())),
        ("freqstr", s(o.freqstr())),
        ("nanos", safe(o.nanos().map(big_int))),
    ])
}

pub fn big_int(v: i128) -> Value {
    match i64::try_from(v) {
        Ok(i) => int(i),
        Err(_) => map(vec![("kind", s("bigint")), ("text", s(v.to_string()))]),
    }
}

// ---------------------------------------------------------------- replay

/// The context of a call: `now`, pendulum's `local` zone (`None`: detected), and the
/// optional `start` (dateutil's parser year), `tz` (`TZ` of the C library) and `step`
/// (an advancing clock); the cases of this crate write no `files`.
pub fn context(call: &Call) -> Result<Context, Error> {
    let ctx = call.arg("ctx")?;
    let Value::Map(keys) = ctx else {
        return Err(err("ctx is not a dict"));
    };
    if keys.contains_key("files") {
        return Err(err("the replay writes no files of a ctx"));
    }
    let now = ctx.get("now")?.as_i64()?;
    let tz = keys
        .get("tz")
        .map(Value::as_str)
        .transpose()?
        .unwrap_or("UTC");
    let clock = match keys.get("step") {
        Some(step) => Clock::Advancing {
            start: now,
            step: step.as_i64()?,
        },
        None => Clock::Frozen(now),
    };
    let mut context = Context::new(TzSource::Bundled, Environ::tz(tz), clock);
    context.start_us = keys
        .get("start")
        .map(Value::as_i64)
        .transpose()?
        .unwrap_or(START);
    context.pendulum_local = match ctx.get("local")? {
        Value::Null => None,
        local => Some(local.as_str()?.to_owned()),
    };
    Ok(context)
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

pub fn replay(
    name: &str,
    run: impl Fn(&Call) -> Result<PdResult<Value>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let ctx = context(call)?;
        // The clone shares the process, so it sees the clock reads of the call.
        let probe = ctx.clone();
        let outcome = with_context(ctx, || run(call))?;
        report.add(call.compare_outcome(outcome));
        if call.changed().any(|n| n == "ctx") {
            report.add(call.compare_after("ctx", ctx_after(call, probe.clock_reads())?));
        }
    }
    report.finish();
    Ok(())
}

/// [`replay`] of a function whose recorder appends the warnings of the call to the
/// argument `warned`: the warnings the port issues are compared with it after the call.
pub fn replay_warned(
    name: &str,
    run: impl Fn(&Call) -> Result<PdResult<Value>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let ctx = context(call)?;
        let probe = ctx.clone();
        let (outcome, warned) = with_context(ctx, || eos_pandas_time::warn::catch(|| run(call)));
        report.add(call.compare_outcome(outcome?));
        report.add(call.compare_after("warned", warnings_value(&warned)));
        if call.changed().any(|n| n == "ctx") {
            report.add(call.compare_after("ctx", ctx_after(call, probe.clock_reads())?));
        }
    }
    report.finish();
    Ok(())
}

/// The recorder's `warned` list: `{"category", "message"}` per warning.
fn warnings_value(warned: &[eos_pandas_time::warn::Warning]) -> Value {
    Value::List(
        warned
            .iter()
            .map(|w| {
                map(vec![
                    ("category", s(w.category)),
                    ("message", s(&w.message)),
                ])
            })
            .collect(),
    )
}

/// Decodes the argument `name`; an exception while building it is the outcome.
macro_rules! arg {
    ($call:expr, $name:expr) => {
        match decode($call.arg($name)?)? {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        }
    };
}

pub fn dict(arg: Arg) -> Vec<(String, Arg)> {
    match arg {
        Arg::Dict(d) => d,
        _ => Vec::new(),
    }
}

pub fn round_mode(method: &str) -> Option<RoundTo> {
    Some(match method {
        "floor" => RoundTo::MinusInfty,
        "ceil" => RoundTo::PlusInfty,
        "round" => RoundTo::NearestHalfEven,
        _ => return None,
    })
}

/// `ambiguous` and `nonexistent` as given; `NotImplementedError` for an argument the
/// replay has no Rust value for (never a silent default).
pub fn localize_args(kwargs: &[(String, Arg)]) -> PdResult<(AmbiguousArg, NonexistentArg)> {
    localize_bound(kwarg(kwargs, "ambiguous"), kwarg(kwargs, "nonexistent"))
}

/// [`localize_args`] of bound parameters (`None`: not given).
pub fn localize_bound(
    ambiguous: Option<&Arg>,
    nonexistent: Option<&Arg>,
) -> PdResult<(AmbiguousArg, NonexistentArg)> {
    let unsupported = |name: &str, arg: &Arg| {
        PdError::not_implemented(format!("the replay passes no {arg:?} as {name}"))
    };
    let ambiguous = match ambiguous {
        None => AmbiguousArg::default(),
        Some(Arg::Bool(b)) => AmbiguousArg::Bool(*b),
        Some(Arg::Str(t)) => AmbiguousArg::Str(t.clone()),
        Some(Arg::List(items)) => AmbiguousArg::List(
            items
                .iter()
                .map(|i| match i {
                    Arg::Bool(b) => Ok(*b),
                    other => Err(unsupported("an ambiguous flag", other)),
                })
                .collect::<PdResult<_>>()?,
        ),
        Some(other) => return Err(unsupported("ambiguous", other)),
    };
    let nonexistent = match nonexistent {
        None => NonexistentArg::default(),
        Some(Arg::Str(t)) => NonexistentArg::Str(t.clone()),
        Some(Arg::Td(td)) => NonexistentArg::Timedelta(td.clone()),
        Some(other @ (Arg::List(_) | Arg::Int(_) | Arg::Float(_) | Arg::Bool(_))) => {
            NonexistentArg::Other(format!("{other:?}"))
        }
        Some(other) => return Err(unsupported("nonexistent", other)),
    };
    Ok((ambiguous, nonexistent))
}

pub fn split_kwargs(args: Arg) -> (Vec<Arg>, Vec<(String, Arg)>) {
    let mut list = match args {
        Arg::List(l) => l,
        _ => Vec::new(),
    };
    let kwargs = match list.last() {
        Some(Arg::Dict(_)) => dict(list.pop().unwrap_or(Arg::None)),
        _ => Vec::new(),
    };
    (list, kwargs)
}

/// Python's binding of the arguments of a call to the parameters of a method: `names` in
/// order, the first `positional` of them by position or keyword, the others by keyword
/// only; `None` for a parameter not given. A call Python would refuse (too many
/// positional arguments, an unknown keyword, a parameter given twice) is no call the
/// replay makes: `NotImplementedError`, which no recorded outcome matches.
pub fn bind<'a>(
    method: &str,
    args: &'a [Arg],
    kwargs: &'a [(String, Arg)],
    names: &[&str],
    positional: usize,
) -> PdResult<Vec<Option<&'a Arg>>> {
    let refused = |what: String| {
        PdError::not_implemented(format!("the replay cannot call {method} with {what}"))
    };
    if args.len() > positional.min(names.len()) {
        return Err(refused(format!("{} positional arguments", args.len())));
    }
    let mut bound: Vec<Option<&Arg>> = vec![None; names.len()];
    for (slot, arg) in bound.iter_mut().zip(args) {
        *slot = Some(arg);
    }
    for (key, value) in kwargs {
        let Some(i) = names.iter().position(|name| name == key) else {
            return Err(refused(format!("the keyword {key}")));
        };
        if bound[i].replace(value).is_some() {
            return Err(refused(format!("{key} twice")));
        }
    }
    Ok(bound)
}

/// A required parameter.
pub fn required<'a>(method: &str, arg: Option<&'a Arg>, name: &str) -> PdResult<&'a Arg> {
    arg.ok_or_else(|| PdError::not_implemented(format!("the replay calls {method} without {name}")))
}

/// A parameter the method hands on as a string (`sep`, `timespec`, `freq`, `format`):
/// the default where absent; `NotImplementedError` for another type.
pub fn str_param(arg: Option<&Arg>, name: &str, default: &str) -> PdResult<String> {
    match arg {
        None => Ok(default.to_owned()),
        Some(Arg::Str(text)) => Ok(text.clone()),
        Some(other) => Err(PdError::not_implemented(format!(
            "the replay passes no {other:?} as {name}"
        ))),
    }
}

/// A parameter typed `str` in Cython (`as_unit(self, str unit, ...)`): Cython refuses an
/// int, float or bool before the body runs, with this `TypeError`.
pub fn cython_str(arg: &Arg, name: &str) -> PdResult<String> {
    let got = match arg {
        Arg::Str(text) => return Ok(text.clone()),
        Arg::Int(_) => "int",
        Arg::Float(_) => "float",
        Arg::Bool(_) => "bool",
        other => {
            return Err(PdError::not_implemented(format!(
                "the replay passes no {other:?} as {name}"
            )));
        }
    };
    Err(PdError::type_error(format!(
        "Argument '{name}' has incorrect type (expected str, got {got})"
    )))
}

/// A `bint` parameter of a Cython method: a bool or an int, the default where absent.
pub fn bint_param(arg: Option<&Arg>, name: &str, default: bool) -> PdResult<bool> {
    match arg {
        None => Ok(default),
        Some(Arg::Bool(b)) => Ok(*b),
        Some(Arg::Int(v)) => Ok(*v != 0),
        Some(other) => Err(PdError::not_implemented(format!(
            "the replay passes no {other:?} as the bint {name}"
        ))),
    }
}

pub fn number(arg: &Arg) -> Option<Number> {
    match arg {
        Arg::Int(i) => Some(Number::Int(*i)),
        Arg::Float(f) => Some(Number::Float(*f)),
        _ => None,
    }
}

pub fn cmp_op(op: &str) -> Option<CmpOp> {
    Some(match op {
        "eq" => CmpOp::Eq,
        "ne" => CmpOp::Ne,
        "lt" => CmpOp::Lt,
        "le" => CmpOp::Le,
        "gt" => CmpOp::Gt,
        "ge" => CmpOp::Ge,
        _ => return None,
    })
}
