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
use eos_pandas_time::nat::{self, NatValue};
use eos_pandas_time::scalar::{self, BinOp, Outcome, Scalar, UnaryOp};

/// `pd.Timestamp(ts_input, **kwargs)`.
fn timestamp_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let input = arg!(call, "ts_input");
    let kwargs = dict(arg!(call, "kwargs"));
    Ok(new_timestamp(&input, &kwargs).map(|ts| encode_ts(ts.as_ref())))
}

#[test]
fn timestamp() -> Result<(), Error> {
    replay("pandastime/timestamp", timestamp_replay)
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

/// `ts.<method>(*args, **kwargs)`, each argument bound to its parameter as Python binds
/// it (see [`bind`]).
fn timestamp_method_call(
    ts: &Timestamp,
    method: &str,
    args: &[Arg],
    kwargs: &[(String, Arg)],
) -> PdResult<Value> {
    let params = |names: &[&str]| bind(method, args, kwargs, names, names.len());
    if let Some(mode) = round_mode(method) {
        let p = params(&["freq", "ambiguous", "nonexistent"])?;
        let freq = offsets::to_offset(&str_param(
            Some(required(method, p[0], "freq")?),
            "freq",
            "",
        )?)?;
        let (ambiguous, nonexistent) = localize_bound(p[1], p[2])?;
        return ts
            .round_to(&freq, mode, &ambiguous, &nonexistent)
            .map(|r| encode_ts(r.as_ref()));
    }
    Ok(match method {
        "tz_convert" => {
            let p = params(&["tz"])?;
            encode_ts(
                ts.tz_convert(&tz_arg(required(method, p[0], "tz")?)?)?
                    .as_ref(),
            )
        }
        "tz_localize" => {
            let p = params(&["tz", "ambiguous", "nonexistent"])?;
            let (ambiguous, nonexistent) = localize_bound(p[1], p[2])?;
            let tz = tz_arg(required(method, p[0], "tz")?)?;
            encode_ts(ts.tz_localize(&tz, &ambiguous, &nonexistent)?.as_ref())
        }
        "as_unit" => {
            let p = params(&["unit", "round_ok"])?;
            let unit = cython_str(required(method, p[0], "unit")?, "unit")?;
            encode_ts(Some(
                &ts.as_unit(&unit, bint_param(p[1], "round_ok", true)?)?,
            ))
        }
        "strftime" => {
            let p = params(&["format"])?;
            s(ts.strftime(&str_param(
                Some(required(method, p[0], "format")?),
                "format",
                "",
            )?)?)
        }
        "isoformat" => {
            let p = params(&["sep", "timespec"])?;
            s(ts.isoformat(
                &str_param(p[0], "sep", "T")?,
                &str_param(p[1], "timespec", "auto")?,
            )?)
        }
        _ => {
            // The methods without parameters, and the property `value`.
            params(&[])?;
            match method {
                "normalize" => encode_ts(ts.normalize()?.as_ref()),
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
                "value" => int(ts.value_ns()?),
                other => return Err(PdError::not_implemented(format!("method {other}"))),
            }
        }
    })
}

/// `NaT.<method>(*args, **kwargs)`: `as_unit` checks its Cython-typed `unit`; every other
/// method of `NaTType` takes any arguments (`*args, **kwargs`, or `isoformat`, which
/// returns `"NaT"` for any), and the recorder reads a property without them.
fn nat_method_call(method: &str, args: &[Arg], kwargs: &[(String, Arg)]) -> PdResult<Value> {
    if method == "as_unit" {
        let p = bind(method, args, kwargs, &["unit", "round_ok"], 2)?;
        cython_str(required(method, p[0], "unit")?, "unit")?;
        bint_param(p[1], "round_ok", true)?;
    }
    nat_attribute(method)
}

/// `NaT.<name>(...)`; a name `NaT` lacks is recorded as a result (see the recorder).
fn nat_attribute(name: &str) -> PdResult<Value> {
    match nat::attribute(name) {
        Ok(NatValue::NaT) => Ok(encode_ts(None)),
        Ok(NatValue::Nan) => Ok(Value::Float(f64::NAN)),
        Ok(NatValue::Str(text)) => Ok(s(text)),
        Ok(NatValue::Int(i)) => Ok(int(i)),
        Ok(NatValue::Bool(b)) => Ok(Value::Bool(b)),
        Ok(NatValue::None) => Ok(Value::Null),
        Ok(NatValue::DateTime(n)) => encode_pydatetime(&n, 0, None),
        Err(error) if error.class == "AttributeError" => Ok(map(vec![
            ("kind", s("AttributeError")),
            ("message", s(error.message)),
        ])),
        Err(error) => Err(error),
    }
}

/// `ts.<method>(*args)` of a Timestamp or `NaT`.
fn timestamp_method_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let value = arg!(call, "ts");
    let method = call.arg("method")?.as_str()?.to_owned();
    let (args, kwargs) = split_kwargs(arg!(call, "args"));
    Ok(match value {
        Arg::Ts(ts) => timestamp_method_call(&ts, &method, &args, &kwargs),
        Arg::NaT => nat_method_call(&method, &args, &kwargs),
        other => return Err(err(format!("not a timestamp: {other:?}"))),
    })
}

#[test]
fn timestamp_method() -> Result<(), Error> {
    replay("pandastime/timestamp_method", timestamp_method_replay)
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
        let (args, kwargs) = split_kwargs(arg!(call, "args"));
        let td = match value {
            Arg::Td(td) => td,
            Arg::NaT => return Ok(nat_method_call(&method, &args, &kwargs)),
            other => return Err(err(format!("not a timedelta: {other:?}"))),
        };
        Ok((|| -> PdResult<Value> {
            let params = |names: &[&str]| bind(&method, &args, &kwargs, names, names.len());
            if let Some(mode) = round_mode(&method) {
                let p = params(&["freq"])?;
                let text = str_param(Some(required(&method, p[0], "freq")?), "freq", "")?;
                let freq = offsets::to_offset(&text)?;
                return td.round_to(&freq, &text, mode).map(|r| encode_td(Some(&r)));
            }
            if method == "as_unit" {
                let p = params(&["unit", "round_ok"])?;
                let unit = cython_str(required(&method, p[0], "unit")?, "unit")?;
                let round_ok = bint_param(p[1], "round_ok", true)?;
                return Ok(encode_td(Some(&td.as_unit(&unit, round_ok)?)));
            }
            // The methods without parameters, and the property `value`.
            params(&[])?;
            Ok(match method.as_str() {
                "total_seconds" => Value::Float(td.total_seconds()),
                "isoformat" => s(td.isoformat()),
                "to_pytimedelta" => encode_duration(&td.to_pytimedelta()?),
                "value" => int(td.value_ns()?),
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

fn scalar(arg: &Arg) -> PdResult<Scalar> {
    Ok(match arg {
        Arg::NaT => Scalar::NaT,
        Arg::Ts(t) => Scalar::Timestamp(t.clone()),
        Arg::Td(t) => Scalar::Timedelta(t.clone()),
        Arg::Offset(o) => Scalar::Offset(o.clone()),
        Arg::Int(i) => Scalar::Int(*i),
        Arg::Float(f) => Scalar::Float(*f),
        other => {
            return Err(PdError::not_implemented(format!(
                "the replay has no scalar for {other:?}"
            )));
        }
    })
}

fn encode_outcome(outcome: Outcome) -> Value {
    match outcome {
        Outcome::NaT => encode_ts(None),
        Outcome::Timestamp(t) => encode_ts(Some(&t)),
        Outcome::Timedelta(t) => encode_td(Some(&t)),
        Outcome::Offset(o) => encode_offset(&o),
        Outcome::Int(i) => big_int(i),
        Outcome::Float(f) => Value::Float(f),
    }
}

fn binary_call(left: &Arg, op: &str, right: &Arg) -> PdResult<Value> {
    let (l, r) = (scalar(left)?, scalar(right)?);
    if op == "hash_eq" {
        return Ok(Value::Bool(scalar::py_hash(&l)? == scalar::py_hash(&r)?));
    }
    if let Some(cmp) = cmp_op(op) {
        return scalar::compare(&l, cmp, &r).map(Value::Bool);
    }
    let op = match op {
        "add" => BinOp::Add,
        "sub" => BinOp::Sub,
        "mul" => BinOp::Mul,
        "truediv" => BinOp::TrueDiv,
        "floordiv" => BinOp::FloorDiv,
        other => return Err(PdError::not_implemented(format!("operator {other}"))),
    };
    scalar::binary(&l, op, &r).map(encode_outcome)
}

/// `left <op> right` of two scalars.
fn binary_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let left = arg!(call, "left");
    let op = call.arg("op")?.as_str()?.to_owned();
    let right = arg!(call, "right");
    Ok(binary_call(&left, &op, &right))
}

#[test]
fn binary() -> Result<(), Error> {
    replay("pandastime/binary", binary_replay)
}

#[test]
fn unary() -> Result<(), Error> {
    replay("pandastime/unary", |call| {
        let value = arg!(call, "value");
        let op = match call.arg("op")?.as_str()? {
            "neg" => UnaryOp::Neg,
            _ => UnaryOp::Abs,
        };
        Ok(scalar(&value).and_then(|v| scalar::unary(op, &v).map(encode_outcome)))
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

/// A unit that makes a whole list of formats ("M8[s],M8[ms]") gives numpy a structured
/// dtype, on which pandas' `get_unit_from_dtype` crashes the process (segfault): no
/// recorded case, a typed refusal, also where `_commastring` drops the byte order `=`
/// of an item numpy refuses alone (`=float64`). A list with an item that is not
/// recognized, or that `np.dtype` refuses, is numpy's error, recorded in
/// `timestamp_method` and `timedelta_method`. Not ported either: a repeat count, which
/// `_commastring` reads with `ast.literal_eval` (a `SyntaxError` for the bare comma of
/// `",,"`), and an item that is itself a comma-separated string (`<<4f`).
#[test]
fn as_unit_structured_dtype_is_not_ported() {
    for (prefix, unit) in [
        ("M8", "s],M8[ms"),
        ("m8", "s],m8[ms"),
        ("M8", "s], <M8[ms"),
        ("M8", "s],=float64,M8[ms"),
        ("M8", "s],=a,M8[ms"),
        ("M8", "s],,M8[ms"),
        ("M8", "s],>,M8[ms"),
        ("M8", "s],2i8,M8[ms"),
        ("M8", "s],<<4f,M8[ms"),
    ] {
        let error = eos_pandas_time::unit::dtype_unit(prefix, unit).unwrap_err();
        assert_eq!(error.class, "NotImplementedError", "{prefix} {unit}");
    }
    let error = eos_pandas_time::unit::dtype_unit("M8", "s],").unwrap_err();
    assert_eq!(
        error.message,
        "format number 2 of \"M8[s],]\" is not recognized"
    );
}

/// One element of a sweep: its result, or the exception as `{"type", "message"}`.
fn sweep_element(outcome: PdResult<Value>) -> Value {
    outcome.unwrap_or_else(|error| {
        map(vec![
            ("type", s(error.class)),
            ("message", s(error.message)),
        ])
    })
}

/// `[_value, unit]`, `None` for `NaT`.
fn value_and_unit(value: Option<(i64, &str)>) -> Value {
    value.map_or(Value::Null, |(v, unit)| Value::list([int(v), s(unit)]))
}

fn ts_value_and_unit(ts: Option<Timestamp>) -> Value {
    value_and_unit(ts.as_ref().map(|t| (t.value(), t.unit())))
}

fn td_value_and_unit(td: Option<Timedelta>) -> Value {
    value_and_unit(td.as_ref().map(|t| (t.value(), t.unit())))
}

#[test]
fn sweep() -> Result<(), Error> {
    replay("pandastime/sweep", |call| {
        let operation = call.arg("operation")?.as_str()?.to_owned();
        let unit = call.arg("unit")?.as_str()?.to_owned();
        let other = arg!(call, "other");
        let reso = || Reso::from_abbrev(&unit).ok_or_else(|| err(format!("unit {unit}")));
        let items: Vec<Value> = match operation.as_str() {
            "timestamp_float" => {
                let args = NewArgs {
                    unit: Some(unit.clone()),
                    ..NewArgs::default()
                };
                let values = call.arg("values")?.to_f64s()?;
                values
                    .iter()
                    .map(|&x| {
                        sweep_element(
                            Timestamp::new(&TsInput::Float(x), &args).map(ts_value_and_unit),
                        )
                    })
                    .collect()
            }
            "timedelta_float" => {
                let values = call.arg("values")?.to_f64s()?;
                values
                    .iter()
                    .map(|&x| {
                        sweep_element(
                            Timedelta::new(&TdInput::Float(x), Some(&unit)).map(td_value_and_unit),
                        )
                    })
                    .collect()
            }
            "timestamp" => {
                let reso = reso()?;
                let values = call.arg("values")?.to_i64s()?;
                values
                    .iter()
                    .map(|&v| {
                        sweep_element(
                            Timestamp::from_value_and_reso(v, reso, None)
                                .map(|t| t.map_or(Value::Null, |t| Value::Float(t.timestamp()))),
                        )
                    })
                    .collect()
            }
            "total_seconds" => {
                let reso = reso()?;
                let values = call.arg("values")?.to_i64s()?;
                values
                    .iter()
                    .map(|&v| {
                        sweep_element(
                            Timedelta::from_value_and_reso(v, reso)
                                .map(|t| Value::Float(t.total_seconds())),
                        )
                    })
                    .collect()
            }
            "td_mul" | "td_div" => {
                let Arg::Td(td) = other else {
                    return Err(err(format!("not a timedelta: {other:?}")));
                };
                let values = call.arg("values")?.to_f64s()?;
                values
                    .iter()
                    .map(|&x| {
                        let number = Number::Float(x);
                        let result = if operation == "td_mul" {
                            td.mul(number)
                        } else {
                            td.div_number(number)
                        };
                        sweep_element(result.map(td_value_and_unit))
                    })
                    .collect()
            }
            other => return Err(err(format!("operation {other}"))),
        };
        Ok(Ok(Value::list(items)))
    })
}

// ---------------------------------------------------------------- pydantic_core.TzInfo

#[test]
fn coretz_timestamp() -> Result<(), Error> {
    replay("pandascoretz/timestamp", timestamp_replay)
}

#[test]
fn coretz_timestamp_method() -> Result<(), Error> {
    replay("pandascoretz/timestamp_method", timestamp_method_replay)
}

#[test]
fn coretz_binary() -> Result<(), Error> {
    replay("pandascoretz/binary", binary_replay)
}
