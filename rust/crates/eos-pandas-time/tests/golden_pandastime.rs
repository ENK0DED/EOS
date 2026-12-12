//! Replays the golden cases of the pandas date and time scalars
//! (`parity/targets/pandastime.py`).
//!
//! The recorder passes timestamps, timedeltas, offsets, date-times and zones as
//! descriptors; this file builds the Rust values from them, calls the port in the context
//! of the call (frozen clock, bundled zone data, `TZ=UTC`) and encodes the result the way
//! the recorder did, so results and exceptions compare bit for bit.

use eos_pandas_time::error::{PdError, PdResult};
use eos_pandas_time::offsets::{self, Offset};
use eos_pandas_time::timedelta::{PyNum, TdHashKey, TdInput, Timedelta};
use eos_pandas_time::timestamp::{
    AmbiguousArg, CmpOp, HashKey, NewArgs, NonexistentArg, Number, PyDateTime, RoundTo, Timespec,
    Timestamp, TsInput,
};
use eos_pandas_time::unit::NAT;
use eos_pandas_time::zone::{TzArg, Zone};
use eos_parity::{Call, Case, Error, Map, Report, Value};
use eos_time::calendar::{EPOCH_ORDINAL, ymd_to_ordinal};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive};
use eos_time::pyint::BigInt;
use eos_time::timedelta::TimeDelta;
use eos_time::tz::{self, Tz, ZoneClass};
use eos_time::tzdb::TzSource;

/// The clock when the modelled process started (`START` of the recorder).
const START: i64 = 1_718_446_830_123_456;

// ---------------------------------------------------------------- values

/// A decoded argument.
#[derive(Clone, Debug)]
enum Arg {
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

fn err(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

fn opt<'a>(map: &'a Map, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

fn decode_tz(desc: &Value) -> Result<Option<Tz>, Error> {
    if desc.is_null() {
        return Ok(None);
    }
    let py = |e: eos_time::error::PyError| err(format!("zone: {e}"));
    Ok(Some(match desc.get("type")?.as_str()? {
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
    }))
}

fn fields(value: &Value) -> Result<Vec<i64>, Error> {
    let mut out: Vec<i64> = value
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    out.resize(7.max(out.len()), 0);
    Ok(out)
}

/// The Rust value of a descriptor; the inner error is an exception of the port.
fn decode(desc: &Value) -> Result<PdResult<Arg>, Error> {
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
            "offset" => match offsets::to_offset(desc.get("freq")?.as_str()?) {
                Ok(o) => Arg::Offset(o),
                Err(e) => return Ok(Err(e)),
            },
            "DateOffset" => Arg::Offset(Offset::DateOffset {
                n: opt(map, "n").map(Value::as_i64).transpose()?.unwrap_or(1),
                days: desc.get("days")?.as_i64()?,
            }),
            other => return Err(err(format!("unknown descriptor {other}"))),
        },
        other => return Err(err(format!("unexpected value {other:?}"))),
    }))
}

fn tz_arg(arg: &Arg) -> PdResult<TzArg> {
    Ok(match arg {
        Arg::None => TzArg::None,
        Arg::Str(s) => TzArg::Str(s.clone()),
        Arg::Int(i) => TzArg::Int(*i),
        Arg::Zone(z) => TzArg::Zone(z.clone()),
        other => return Err(PdError::type_error(format!("not a zone: {other:?}"))),
    })
}

fn ts_input(arg: &Arg) -> PdResult<TsInput> {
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

fn kwarg<'a>(kwargs: &'a [(String, Arg)], name: &str) -> Option<&'a Arg> {
    kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn new_timestamp(input: &Arg, kwargs: &[(String, Arg)]) -> PdResult<Option<Timestamp>> {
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

fn py_num(arg: &Arg) -> PdResult<PyNum> {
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

fn new_timedelta(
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

fn raised(e: &PdError) -> Value {
    let mut entries = vec![("type", s(e.class)), ("message", s(e.message.clone()))];
    if let Some(cause) = &e.cause {
        entries.push(("cause", raised(cause)));
    }
    map(entries)
}

fn safe(r: PdResult<Value>) -> Value {
    match r {
        Ok(v) => v,
        Err(e) => map(vec![("raises", raised(&e))]),
    }
}

fn encode_tz_desc(zone: Option<&Zone>) -> Value {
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
    }
}

fn encode_duration(td: &TimeDelta) -> Value {
    map(vec![
        ("kind", s("duration")),
        ("class", s("timedelta")),
        ("days", int(td.days())),
        ("seconds", int(td.seconds())),
        ("microseconds", int(td.microseconds())),
    ])
}

fn wall_us(n: &Naive) -> i64 {
    let days = ymd_to_ordinal(n.year, n.month, n.day) - EPOCH_ORDINAL;
    ((days * 86400 + i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second))
        * 1_000_000)
        + i64::from(n.microsecond)
}

fn encode_pydatetime(n: &Naive, fold: u8, zone: Option<&Zone>) -> PdResult<Value> {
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

fn encode_ts(ts: Option<&Timestamp>) -> Value {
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
        ("isoformat", safe(ts.isoformat('T', Timespec::Auto).map(s))),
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

fn encode_td(td: Option<&Timedelta>) -> Value {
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

fn encode_offset(o: &Offset) -> Value {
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

fn big_int(v: i128) -> Value {
    match i64::try_from(v) {
        Ok(i) => int(i),
        Err(_) => map(vec![("kind", s("bigint")), ("text", s(v.to_string()))]),
    }
}

// ---------------------------------------------------------------- replay

fn context(call: &Call) -> Result<Context, Error> {
    let ctx = call.arg("ctx")?;
    let now = ctx.get("now")?.as_i64()?;
    let mut context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
    context.start_us = START;
    context.pendulum_local = Some("UTC".to_owned());
    Ok(context)
}

fn replay(name: &str, run: impl Fn(&Call) -> Result<PdResult<Value>, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = with_context(context(call)?, || run(call))?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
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

fn dict(arg: Arg) -> Vec<(String, Arg)> {
    match arg {
        Arg::Dict(d) => d,
        _ => Vec::new(),
    }
}

#[test]
fn timestamp() -> Result<(), Error> {
    replay("pandastime/timestamp", |call| {
        let input = arg!(call, "ts_input");
        let kwargs = dict(arg!(call, "kwargs"));
        Ok(new_timestamp(&input, &kwargs).map(|ts| encode_ts(ts.as_ref())))
    })
}

#[test]
fn timestamp_now() -> Result<(), Error> {
    replay("pandastime/timestamp_now", |call| {
        let tz = arg!(call, "tz");
        let now = tz_arg(&tz).and_then(|t| Timestamp::now(&t));
        // `Timestamp("now", tz=tz)` runs the same body; it must agree.
        if let (Ok(a), Arg::Str(_) | Arg::None) = (&now, &tz) {
            let args = NewArgs {
                tz: Some(tz_arg(&tz).map_err(|e| err(e.to_string()))?),
                ..NewArgs::default()
            };
            let b = Timestamp::new(&TsInput::Str("now".to_owned()), &args)
                .map_err(|e| err(e.to_string()))?;
            if encode_ts(a.as_ref()) != encode_ts(b.as_ref()) {
                return Err(err("Timestamp(\"now\") differs from Timestamp.now()"));
            }
        }
        Ok(now.map(|ts| encode_ts(ts.as_ref())))
    })
}

fn round_mode(method: &str) -> Option<RoundTo> {
    Some(match method {
        "floor" => RoundTo::MinusInfty,
        "ceil" => RoundTo::PlusInfty,
        "round" => RoundTo::NearestHalfEven,
        _ => return None,
    })
}

fn localize_args(kwargs: &[(String, Arg)]) -> (AmbiguousArg, NonexistentArg) {
    let ambiguous = match kwarg(kwargs, "ambiguous") {
        Some(Arg::Bool(b)) => AmbiguousArg::Bool(*b),
        Some(Arg::Str(t)) => AmbiguousArg::Str(t.clone()),
        Some(Arg::List(items)) => {
            AmbiguousArg::List(items.iter().map(|i| matches!(i, Arg::Bool(true))).collect())
        }
        _ => AmbiguousArg::default(),
    };
    let nonexistent = match kwarg(kwargs, "nonexistent") {
        Some(Arg::Str(t)) => NonexistentArg::Str(t.clone()),
        _ => NonexistentArg::default(),
    };
    (ambiguous, nonexistent)
}

fn timestamp_method_call(
    ts: &Timestamp,
    method: &str,
    args: &[Arg],
    kwargs: &[(String, Arg)],
) -> PdResult<Value> {
    let str_arg = |i: usize| match args.get(i) {
        Some(Arg::Str(t)) => t.clone(),
        _ => String::new(),
    };
    if let Some(mode) = round_mode(method) {
        let freq = offsets::to_offset(&str_arg(0))?;
        let (ambiguous, nonexistent) = localize_args(kwargs);
        return ts
            .round_to(&freq, mode, &ambiguous, &nonexistent)
            .map(|r| encode_ts(r.as_ref()));
    }
    Ok(match method {
        "tz_convert" => encode_ts(ts.tz_convert(&tz_arg(&args[0])?)?.as_ref()),
        "tz_localize" => {
            let (ambiguous, nonexistent) = localize_args(kwargs);
            encode_ts(
                ts.tz_localize(&tz_arg(&args[0])?, &ambiguous, &nonexistent)?
                    .as_ref(),
            )
        }
        "normalize" => encode_ts(ts.normalize()?.as_ref()),
        "as_unit" => {
            let round_ok = !matches!(args.get(1), Some(Arg::Bool(false)));
            encode_ts(Some(&ts.as_unit(&str_arg(0), round_ok)?))
        }
        "strftime" => s(ts.strftime(&str_arg(0))?),
        "isoformat" => {
            let sep = args
                .first()
                .map_or('T', |_| str_arg(0).chars().next().unwrap_or('T'));
            let timespec = match args.get(1) {
                Some(Arg::Str(t)) => Timespec::parse(t)?,
                _ => Timespec::Auto,
            };
            s(ts.isoformat(sep, timespec)?)
        }
        "to_pydatetime" => {
            let (n, fold, zone) = ts.to_pydatetime()?;
            encode_pydatetime(&n, fold, zone.as_ref())?
        }
        "date" => {
            let d = ts.date()?;
            map(vec![
                ("kind", s("date")),
                ("class", s("stdlib")),
                (
                    "fields",
                    Value::list([d.year, i64::from(d.month), i64::from(d.day)]),
                ),
            ])
        }
        "timestamp" => Value::Float(ts.timestamp()),
        "weekday" => int(ts.weekday()),
        "utcoffset" => ts
            .utcoffset()?
            .as_ref()
            .map_or(Value::Null, encode_duration),
        "dst" => ts.dst()?.as_ref().map_or(Value::Null, encode_duration),
        "tzname" => ts.tzname().map_or(Value::Null, s),
        other => return Err(PdError::not_implemented(format!("method {other}"))),
    })
}

fn split_kwargs(args: Arg) -> (Vec<Arg>, Vec<(String, Arg)>) {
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

#[test]
fn timestamp_method() -> Result<(), Error> {
    replay("pandastime/timestamp_method", |call| {
        let value = arg!(call, "ts");
        let method = call.arg("method")?.as_str()?.to_owned();
        let (args, kwargs) = split_kwargs(arg!(call, "args"));
        let Arg::Ts(ts) = value else {
            return Err(err(format!("not a timestamp: {value:?}")));
        };
        Ok(timestamp_method_call(&ts, &method, &args, &kwargs))
    })
}

#[test]
fn timedelta() -> Result<(), Error> {
    replay("pandastime/timedelta", |call| {
        let input = arg!(call, "td_input");
        let unit = match call.arg("unit")? {
            Value::Null => None,
            v => Some(v.as_str()?.to_owned()),
        };
        let kwargs = dict(arg!(call, "kwargs"));
        Ok(new_timedelta(&input, unit.as_deref(), &kwargs).map(|td| encode_td(td.as_ref())))
    })
}

#[test]
fn timedelta_method() -> Result<(), Error> {
    replay("pandastime/timedelta_method", |call| {
        let value = arg!(call, "td");
        let method = call.arg("method")?.as_str()?.to_owned();
        let (args, _) = split_kwargs(arg!(call, "args"));
        let Arg::Td(td) = value else {
            return Err(err(format!("not a timedelta: {value:?}")));
        };
        let text = match args.first() {
            Some(Arg::Str(t)) => t.clone(),
            _ => String::new(),
        };
        Ok((|| -> PdResult<Value> {
            if let Some(mode) = round_mode(&method) {
                let freq = offsets::to_offset(&text)?;
                return td.round_to(&freq, &text, mode).map(|r| encode_td(Some(&r)));
            }
            Ok(match method.as_str() {
                "total_seconds" => Value::Float(td.total_seconds()),
                "isoformat" => s(td.isoformat()),
                "as_unit" => {
                    let round_ok = !matches!(args.get(1), Some(Arg::Bool(false)));
                    encode_td(Some(&td.as_unit(&text, round_ok)?))
                }
                "to_pytimedelta" => encode_duration(&td.to_pytimedelta()?),
                other => return Err(PdError::not_implemented(format!("method {other}"))),
            })
        })())
    })
}

#[test]
fn to_offset() -> Result<(), Error> {
    replay("pandastime/to_offset", |call| {
        let freq = call.arg("freq")?.as_str()?.to_owned();
        Ok(offsets::to_offset(&freq).map(|o| encode_offset(&o)))
    })
}

fn number(arg: &Arg) -> Option<Number> {
    match arg {
        Arg::Int(i) => Some(Number::Int(*i)),
        Arg::Float(f) => Some(Number::Float(*f)),
        _ => None,
    }
}

fn cmp_op(op: &str) -> Option<CmpOp> {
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

fn ts_hash(ts: &Timestamp) -> PdResult<HashKey> {
    ts.hash_key()
}

fn td_hash(td: &Timedelta) -> TdHashKey {
    td.hash_key()
}

fn binary_call(left: &Arg, op: &str, right: &Arg) -> PdResult<Value> {
    let ts = |t: PdResult<Option<Timestamp>>| t.map(|t| encode_ts(t.as_ref()));
    let td = |t: PdResult<Option<Timedelta>>| t.map(|t| encode_td(t.as_ref()));
    match (left, op, right) {
        (Arg::Ts(a), "add", Arg::Td(b)) => ts(a.add_timedelta(b)),
        (Arg::Ts(a), "sub", Arg::Td(b)) => ts(a.sub_timedelta(b)),
        (Arg::Ts(a), "add", Arg::Offset(o)) => ts(o.add_to(Some(a))),
        (Arg::Ts(a), "sub", Arg::Offset(o)) => ts(o.subtract_from(Some(a))),
        (Arg::Ts(a), "sub", Arg::Ts(b)) => td(a.sub_timestamp(b)),
        (Arg::Ts(_) | Arg::Td(_), "add" | "sub", Arg::NaT) => Ok(encode_ts(None)),
        (Arg::Ts(a), "hash_eq", Arg::Ts(b)) => Ok(Value::Bool(ts_hash(a)? == ts_hash(b)?)),
        (Arg::Ts(a), op, Arg::Ts(b)) if cmp_op(op).is_some() => a
            .compare(Some(b), cmp_op(op).unwrap_or(CmpOp::Eq))
            .map(Value::Bool),
        (Arg::Ts(a), op, Arg::NaT) if cmp_op(op).is_some() => a
            .compare(None, cmp_op(op).unwrap_or(CmpOp::Eq))
            .map(Value::Bool),
        (Arg::Td(a), "add", Arg::Td(b)) => a.add(b).map(|r| encode_td(Some(&r))),
        (Arg::Td(a), "sub", Arg::Td(b)) => a.sub(b).map(|r| encode_td(Some(&r))),
        (Arg::Td(a), "truediv", Arg::Td(b)) => a.truediv(Some(b)).map(Value::Float),
        (Arg::Td(a), "truediv", Arg::NaT) => a.truediv(None).map(Value::Float),
        (Arg::Td(a), "floordiv", Arg::Td(b)) => a
            .floordiv(Some(b))
            .map(|q| q.map_or(Value::Float(f64::NAN), big_int)),
        (Arg::Td(a), "hash_eq", Arg::Td(b)) => Ok(Value::Bool(td_hash(a) == td_hash(b))),
        (Arg::Td(a), op, Arg::Td(b)) if cmp_op(op).is_some() => Ok(Value::Bool(
            a.compare(Some(b), cmp_op(op).unwrap_or(CmpOp::Eq)),
        )),
        (Arg::Td(a), op, Arg::NaT) if cmp_op(op).is_some() => Ok(Value::Bool(
            a.compare(None, cmp_op(op).unwrap_or(CmpOp::Eq)),
        )),
        (Arg::Td(a), "mul", n) if number(n).is_some() => {
            td(a.mul(number(n).unwrap_or(Number::Int(0))))
        }
        (Arg::Td(a), "truediv", n) if number(n).is_some() => {
            td(a.div_number(number(n).unwrap_or(Number::Int(0))))
        }
        (Arg::Td(a), "floordiv", n) if number(n).is_some() => {
            td(a.floordiv_number(number(n).unwrap_or(Number::Int(0))))
        }
        _ => Err(PdError::not_implemented(format!("{left:?} {op} {right:?}"))),
    }
}

#[test]
fn binary() -> Result<(), Error> {
    replay("pandastime/binary", |call| {
        let left = arg!(call, "left");
        let op = call.arg("op")?.as_str()?.to_owned();
        let right = arg!(call, "right");
        Ok(binary_call(&left, &op, &right))
    })
}

#[test]
fn unary() -> Result<(), Error> {
    replay("pandastime/unary", |call| {
        let value = arg!(call, "value");
        let op = call.arg("op")?.as_str()?.to_owned();
        Ok(match (&value, op.as_str()) {
            (Arg::Td(t), "neg") => t.neg().map(|r| encode_td(Some(&r))),
            (Arg::Td(t), "abs") => t.abs().map(|r| encode_td(Some(&r))),
            (Arg::Offset(o), "neg") => o.neg().map(|r| encode_offset(&r)),
            _ => Err(PdError::not_implemented(format!("{op} {value:?}"))),
        })
    })
}

#[test]
fn nat_sentinel_is_the_smallest_int64() {
    assert_eq!(NAT, i64::MIN);
    let _ = BigInt::from(0);
}
