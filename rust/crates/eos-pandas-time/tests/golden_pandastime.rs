//! Replays the golden cases of the pandas date and time scalars
//! (`parity/targets/pandastime.py`).
//!
//! The recorder passes timestamps, timedeltas, offsets, date-times and zones as
//! descriptors; this file builds the Rust values from them, calls the port in the context
//! of the call (frozen clock, bundled zone data, `TZ=UTC`) and encodes the result the way
//! the recorder did, so results and exceptions compare bit for bit.

#[macro_use]
mod common;

use common::*;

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

fn timestamp_method_call(
    ts: &Timestamp,
    method: &str,
    args: &[Arg],
    kwargs: &[(String, Arg)],
) -> PdResult<Value> {
    let str_arg = |i: usize| match args.get(i) {
        Some(Arg::Str(t)) => Ok(t.clone()),
        other => Err(PdError::not_implemented(format!(
            "the replay passes only a string as argument {i}, not {other:?}"
        ))),
    };
    if let Some(mode) = round_mode(method) {
        let freq = offsets::to_offset(&str_arg(0)?)?;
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
        "as_unit" => encode_ts(Some(&ts.as_unit(&str_arg(0)?, bool_arg(args, 1, true)?)?)),
        "strftime" => s(ts.strftime(&str_arg(0)?)?),
        "isoformat" => {
            let sep = args.first().map_or(Ok('T'), |_| {
                str_arg(0).map(|t| t.chars().next().unwrap_or('T'))
            })?;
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
        "tzname" => ts.tzname()?.map_or(Value::Null, s),
        other => return Err(PdError::not_implemented(format!("method {other}"))),
    })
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
                "as_unit" => encode_td(Some(&td.as_unit(&text, bool_arg(&args, 1, true)?)?)),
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
fn round_nsint64() -> Result<(), Error> {
    replay("pandastime/round_nsint64", |call| {
        let value = call.arg("value")?.as_i64()?;
        let mode =
            round_mode(call.arg("mode")?.as_str()?).ok_or_else(|| err("unknown rounding mode"))?;
        let unit = call.arg("unit")?.as_i64()?;
        Ok(timestamp::round_nsint64(value, mode, unit).map(int))
    })
}

#[test]
fn nat_sentinel_is_the_smallest_int64() {
    assert_eq!(NAT, i64::MIN);
    let _ = BigInt::from(0);
}

/// numpy dies of SIGFPE on a zero divisor in datetime metadata, so there is no recorded
/// case: the port refuses it with a typed error.
#[test]
fn as_unit_zero_divisor_is_not_ported() {
    for unit in ["s/0", "D/0", "ms/4294967296"] {
        let error = eos_pandas_time::unit::datetime64_unit(unit).unwrap_err();
        assert_eq!(error.class, "NotImplementedError", "{unit}");
    }
    let error = eos_pandas_time::unit::datetime64_unit("generic/0").unwrap_err();
    assert_eq!(error.class, "ValueError");
}
