//! Replays the golden cases of `DatetimeIndex` and `TimedeltaIndex`
//! (`parity/targets/pandasindex.py`).
//!
//! An index descriptor holds the int64 values (the int64 minimum for `NaT`), the unit and
//! the zone;
//! this file builds the index from them, calls the port in the context of the call and
//! encodes the result as the recorder did: an index with its int64 values, unit, zone and
//! dtype, any other `pandas.Index` with its dtype and values, a numpy array as itself.

#[macro_use]
mod common;

use common::*;
use eos_pandas_time::construct::{self, IndexData};
use eos_pandas_time::index::{
    DATETIME_BOOL_FIELDS, DatetimeIndex, Field, NumArray, TimedeltaIndex,
};
use eos_pandas_time::indexops::{self, IndexOutcome, Operand};
use eos_pandas_time::range::{self, DateRange, Endpoint, Freq, Periods};
use eos_pandas_time::scalar::{BinOp, Scalar, UnaryOp};
use eos_pandas_time::timestamp::PyDateTime;
use eos_pandas_time::todatetime::{self, Element, Input, Options, Output, Values};
use eos_parity::Array;

/// A decoded argument: an index, or a scalar argument of the scalar replay.
enum IArg {
    Datetimes(DatetimeIndex),
    Timedeltas(TimedeltaIndex),
    Other(Arg),
}

/// The int64 values of an index descriptor (the int64 minimum for `NaT`).
fn raw_values(desc: &Value) -> Result<Vec<i64>, Error> {
    match desc {
        Value::Array(a) => a.to_i64(),
        _ => Err(err("index values must be an int64 array")),
    }
}

fn decode_index(desc: &Value) -> Result<PdResult<IArg>, Error> {
    let kind = match desc {
        Value::Map(m) => m.get("kind").map(Value::as_str).transpose()?,
        _ => None,
    };
    match kind {
        Some("DatetimeIndex") => {
            let values = raw_values(desc.get("values")?)?;
            let reso = raw_reso(desc)?;
            let tz = decode_tz(desc.get("tz")?)?.map(Zone::Py);
            Ok(Ok(IArg::Datetimes(DatetimeIndex::new(values, reso, tz))))
        }
        Some("TimedeltaIndex") => {
            let values = raw_values(desc.get("values")?)?;
            Ok(Ok(IArg::Timedeltas(TimedeltaIndex::new(
                values,
                raw_reso(desc)?,
            ))))
        }
        _ => Ok(decode(desc)?.map(IArg::Other)),
    }
}

macro_rules! iarg {
    ($call:expr, $name:expr) => {
        match decode_index($call.arg($name)?)? {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        }
    };
}

fn operand(arg: IArg) -> PdResult<Operand> {
    Ok(match arg {
        IArg::Datetimes(d) => Operand::Datetimes(d),
        IArg::Timedeltas(t) => Operand::Timedeltas(t),
        IArg::Other(a) => Operand::Scalar(match a {
            Arg::NaT => Scalar::NaT,
            Arg::Ts(t) => Scalar::Timestamp(t),
            Arg::Td(t) => Scalar::Timedelta(t),
            Arg::Offset(o) => Scalar::Offset(o),
            Arg::Int(i) => Scalar::Int(i),
            Arg::Float(f) => Scalar::Float(f),
            other => {
                return Err(PdError::not_implemented(format!(
                    "the replay has no operand for {other:?}"
                )));
            }
        }),
    })
}

// ---------------------------------------------------------------- encoders

fn i64_array(values: &[i64]) -> Value {
    Value::Array(Array::from_i64(&[values.len()], values))
}

fn f64_array(values: &[f64]) -> Value {
    Value::Array(Array::from_f64(&[values.len()], values))
}

fn encode_dti(d: &DatetimeIndex) -> PdResult<Value> {
    Ok(map(vec![
        ("kind", s("DatetimeIndex")),
        ("values", i64_array(d.values())),
        ("unit", s(d.unit())),
        ("tz", encode_tz_desc(d.tz())),
        ("dtype", s(d.dtype()?)),
    ]))
}

fn encode_tdi(t: &TimedeltaIndex) -> Value {
    map(vec![
        ("kind", s("TimedeltaIndex")),
        ("values", i64_array(t.values())),
        ("unit", s(t.unit())),
        ("dtype", s(t.dtype())),
    ])
}

/// A `pandas.Index` of numbers: `Index.to_numpy()` is a read-only view.
fn encode_index(dtype: &str, values: Value) -> Value {
    let values = match values {
        Value::Array(a) => Value::Array(a.read_only()),
        other => other,
    };
    map(vec![
        ("kind", s("Index")),
        ("dtype", s(dtype)),
        ("values", values),
    ])
}

fn encode_field(field: &Field) -> PdResult<Value> {
    let values = match field.dtype {
        "float64" => {
            #[allow(clippy::cast_precision_loss)]
            let floats: Vec<f64> = field
                .values
                .iter()
                .map(|v| v.map_or(f64::NAN, |x| x as f64))
                .collect();
            f64_array(&floats)
        }
        "int32" => {
            let ints = field
                .values
                .iter()
                .map(|v| {
                    v.and_then(|x| i32::try_from(x).ok())
                        .ok_or_else(|| PdError::not_implemented("an int32 field beyond int32"))
                })
                .collect::<PdResult<Vec<i32>>>()?;
            Value::Array(Array::from_i32(&[ints.len()], &ints))
        }
        _ => {
            let ints: Vec<i64> = field.values.iter().map(|v| v.unwrap_or(NAT)).collect();
            i64_array(&ints)
        }
    };
    Ok(encode_index(field.dtype, values))
}

fn encode_numbers(numbers: &NumArray) -> Value {
    match numbers {
        NumArray::Int64(v) => encode_index("int64", i64_array(v)),
        NumArray::Float64(v) => encode_index("float64", f64_array(v)),
    }
}

fn encode_bools(values: &[bool]) -> Value {
    Value::Array(Array::from_bool(&[values.len()], values))
}

fn encode_positions(order: &[usize]) -> PdResult<Value> {
    let ints = order
        .iter()
        .map(|&i| i64::try_from(i).map_err(|_| PdError::not_implemented("a position beyond int64")))
        .collect::<PdResult<Vec<i64>>>()?;
    Ok(i64_array(&ints))
}

fn encode_outcome(outcome: &IndexOutcome) -> PdResult<Value> {
    Ok(match outcome {
        IndexOutcome::Datetimes(d) => encode_dti(d)?,
        IndexOutcome::Timedeltas(t) => encode_tdi(t),
        IndexOutcome::Bools(b) => encode_bools(b),
        IndexOutcome::Index(n) => encode_numbers(n),
        IndexOutcome::Bool(b) => Value::Bool(*b),
    })
}

// ---------------------------------------------------------------- methods

fn str_arg(args: &[Arg], i: usize) -> PdResult<String> {
    match args.get(i) {
        Some(Arg::Str(text)) => Ok(text.clone()),
        other => Err(PdError::not_implemented(format!(
            "the replay passes no {other:?} as a string"
        ))),
    }
}

/// `sort_values(*, return_indexer=False, ascending=True, na_position="last", key=None)`:
/// only `ascending` has a Rust value.
fn ascending(method: &str, args: &[Arg], kwargs: &[(String, Arg)]) -> PdResult<bool> {
    let p = bind(
        method,
        args,
        kwargs,
        &["ascending", "return_indexer", "na_position", "key"],
        0,
    )?;
    if let Some(other) = p[1..].iter().flatten().next() {
        return Err(PdError::not_implemented(format!(
            "the replay passes no {other:?} to sort_values"
        )));
    }
    match p[0] {
        None => Ok(true),
        Some(Arg::Bool(b)) => Ok(*b),
        Some(other) => Err(PdError::not_implemented(format!("ascending={other:?}"))),
    }
}

/// `round(freq, ambiguous="raise", nonexistent="raise")` and `floor`, `ceil`, bound.
fn round_params<'a>(
    method: &str,
    args: &'a [Arg],
    kwargs: &'a [(String, Arg)],
) -> PdResult<(offsets::Offset, Option<&'a Arg>, Option<&'a Arg>)> {
    let p = bind(
        method,
        args,
        kwargs,
        &["freq", "ambiguous", "nonexistent"],
        3,
    )?;
    let freq = str_param(Some(required(method, p[0], "freq")?), "freq", "")?;
    Ok((offsets::to_offset(&freq)?, p[1], p[2]))
}

/// The position of `index[key]` for an int key of an index of `len` values: from the end
/// for a negative key, numpy's `IndexError` outside.
fn position(method: &str, key: Option<&Arg>, len: usize) -> PdResult<usize> {
    let key = match required(method, key, "key")? {
        Arg::Int(k) => *k,
        _ => return Err(PdError::not_implemented("a key other than an int")),
    };
    let size = i64::try_from(len).map_err(|_| PdError::not_implemented("a huge index"))?;
    let at = if key < 0 { key + size } else { key };
    usize::try_from(at)
        .ok()
        .filter(|&i| i < len)
        .ok_or_else(|| {
            PdError::new(
                "IndexError",
                format!("index {key} is out of bounds for axis 0 with size {len}"),
            )
        })
}

/// The methods of a `DatetimeIndex`, each argument bound as Python binds it (see
/// [`bind`]); the fields and properties take none.
fn datetimes_method(d: &DatetimeIndex, method: &str, args: Arg) -> PdResult<Value> {
    let (args, kwargs) = split_kwargs(args);
    let params = |names: &[&str]| bind(method, &args, &kwargs, names, names.len());
    if let Some(mode) = round_mode(method) {
        let (freq, ambiguous, nonexistent) = round_params(method, &args, &kwargs)?;
        let (ambiguous, nonexistent) = localize_bound(ambiguous, nonexistent)?;
        return encode_dti(&d.round_to(&freq, mode, &ambiguous, &nonexistent)?);
    }
    match method {
        "__getitem__" => {
            let p = params(&["key"])?;
            Ok(encode_ts(d.get(position(method, p[0], d.len())?)?.as_ref()))
        }
        "sort_values" => encode_dti(&d.sort_values(ascending(method, &args, &kwargs)?)),
        // `as_unit(unit)`: the index passes `round_ok=True` on.
        "as_unit" => {
            let p = params(&["unit"])?;
            let unit = str_param(Some(required(method, p[0], "unit")?), "unit", "")?;
            encode_dti(&d.as_unit(&unit, true)?)
        }
        "tz_convert" => {
            let p = params(&["tz"])?;
            encode_dti(&d.tz_convert(&tz_arg(required(method, p[0], "tz")?)?)?)
        }
        "tz_localize" => {
            let p = params(&["tz", "ambiguous", "nonexistent"])?;
            let (ambiguous, nonexistent) = localize_bound(p[1], p[2])?;
            let tz = tz_arg(required(method, p[0], "tz")?)?;
            encode_dti(&d.tz_localize(&tz, &ambiguous, &nonexistent)?)
        }
        _ => {
            // `argsort(*args, **kwargs)` passes nothing on here; the rest take nothing.
            params(&[])?;
            match method {
                "unit" => Ok(s(d.unit())),
                "is_monotonic_increasing" => Ok(Value::Bool(d.is_monotonic_increasing())),
                "is_monotonic_decreasing" => Ok(Value::Bool(d.is_monotonic_decreasing())),
                "is_unique" => Ok(Value::Bool(d.is_unique())),
                "has_duplicates" => Ok(Value::Bool(d.has_duplicates())),
                "argsort" => encode_positions(&d.argsort()?),
                "normalize" => encode_dti(&d.normalize()?),
                field if DATETIME_BOOL_FIELDS.contains(&field) => {
                    let values = d.bool_field(field)?;
                    Ok(Value::Array(Array::from_bool(&[values.len()], &values)))
                }
                field => encode_field(&d.field(field)?),
            }
        }
    }
}

/// The methods of a `TimedeltaIndex`, bound as [`datetimes_method`] binds them.
fn timedeltas_method(t: &TimedeltaIndex, method: &str, args: Arg) -> PdResult<Value> {
    let (args, kwargs) = split_kwargs(args);
    let params = |names: &[&str]| bind(method, &args, &kwargs, names, names.len());
    if let Some(mode) = round_mode(method) {
        // `TimelikeOps._round` reads `ambiguous` and `nonexistent` only for an aware
        // index: a timedelta index takes and ignores them.
        let (freq, _, _) = round_params(method, &args, &kwargs)?;
        return Ok(encode_tdi(&t.round_to(&freq, mode)?));
    }
    match method {
        "__getitem__" => {
            let p = params(&["key"])?;
            Ok(encode_td(t.get(position(method, p[0], t.len())?)?.as_ref()))
        }
        "sort_values" => Ok(encode_tdi(
            &t.sort_values(ascending(method, &args, &kwargs)?),
        )),
        "as_unit" => {
            let p = params(&["unit"])?;
            let unit = str_param(Some(required(method, p[0], "unit")?), "unit", "")?;
            Ok(encode_tdi(&t.as_unit(&unit, true)?))
        }
        _ => {
            params(&[])?;
            match method {
                "unit" => Ok(s(t.unit())),
                "is_monotonic_increasing" => Ok(Value::Bool(t.is_monotonic_increasing())),
                "is_monotonic_decreasing" => Ok(Value::Bool(t.is_monotonic_decreasing())),
                "is_unique" => Ok(Value::Bool(t.is_unique())),
                "has_duplicates" => Ok(Value::Bool(t.has_duplicates())),
                "argsort" => encode_positions(&t.argsort()?),
                "total_seconds" => Ok(encode_index("float64", f64_array(&t.total_seconds()))),
                field => encode_field(&t.field(field)?),
            }
        }
    }
}

/// `index.<method>(*args)` of a DatetimeIndex or TimedeltaIndex.
fn index_method_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let index = iarg!(call, "index");
    let method = call.arg("method")?.as_str()?.to_owned();
    let args = arg!(call, "args");
    Ok(match index {
        IArg::Datetimes(d) => datetimes_method(&d, &method, args),
        IArg::Timedeltas(t) => timedeltas_method(&t, &method, args),
        IArg::Other(other) => Err(PdError::not_implemented(format!("not an index: {other:?}"))),
    })
}

#[test]
fn index_method() -> Result<(), Error> {
    replay("pandasindex/index_method", index_method_replay)
}

fn binary_call(left: IArg, op: &str, right: IArg) -> PdResult<Value> {
    let (l, r) = (operand(left)?, operand(right)?);
    if let Some(cmp) = cmp_op(op) {
        return encode_outcome(&indexops::compare(&l, cmp, &r)?);
    }
    let op = match op {
        "add" => BinOp::Add,
        "sub" => BinOp::Sub,
        "mul" => BinOp::Mul,
        "truediv" => BinOp::TrueDiv,
        "floordiv" => BinOp::FloorDiv,
        other => return Err(PdError::not_implemented(format!("operator {other}"))),
    };
    encode_outcome(&indexops::binary(&l, op, &r)?)
}

#[test]
fn index_binary() -> Result<(), Error> {
    replay("pandasindex/index_binary", |call| {
        let left = iarg!(call, "left");
        let op = call.arg("op")?.as_str()?.to_owned();
        let right = iarg!(call, "right");
        Ok(binary_call(left, &op, right))
    })
}

#[test]
fn index_method_sweep() -> Result<(), Error> {
    replay("pandasindex/index_method_sweep", |call| {
        let index = iarg!(call, "index");
        let method = call.arg("method")?.as_str()?.to_owned();
        let args = arg!(call, "args");
        Ok(match index {
            IArg::Datetimes(d) => datetimes_method(&d, &method, args),
            IArg::Timedeltas(t) => timedeltas_method(&t, &method, args),
            IArg::Other(other) => Err(PdError::not_implemented(format!("not an index: {other:?}"))),
        })
    })
}

#[test]
fn index_binary_sweep() -> Result<(), Error> {
    replay("pandasindex/index_binary_sweep", |call| {
        let left = iarg!(call, "left");
        let op = call.arg("op")?.as_str()?.to_owned();
        let right = iarg!(call, "right");
        Ok(binary_call(left, &op, right))
    })
}

#[test]
fn index_unary() -> Result<(), Error> {
    replay("pandasindex/index_unary", |call| {
        let index = iarg!(call, "index");
        let op = match call.arg("op")?.as_str()? {
            "neg" => UnaryOp::Neg,
            _ => UnaryOp::Abs,
        };
        Ok(operand(index).and_then(|o| encode_outcome(&indexops::unary(op, &o)?)))
    })
}

#[test]
fn argsort_of_equal_values_is_not_ported() {
    // numpy orders equal values by an unstable sort (introsort or a SIMD kernel of the
    // CPU), so the recorder has no case for them and the port refuses them typed.
    let ties = DatetimeIndex::new(vec![5, NAT, 5], Reso::S, None);
    let error = ties.argsort().err().map(|e| e.class);
    assert_eq!(error, Some("NotImplementedError"));
    let distinct = TimedeltaIndex::new(vec![5, NAT, NAT, 4], Reso::S);
    assert_eq!(distinct.argsort().ok(), Some(vec![3, 0, 1, 2]));
}

// ---------------------------------------------------------------- date_range

fn endpoint(arg: &Arg) -> PdResult<Option<Endpoint>> {
    Ok(match arg {
        Arg::None => None,
        Arg::NaT => Some(Endpoint::NaT),
        other => Some(Endpoint::Value(ts_input(other)?)),
    })
}

fn date_range_args(kwargs: &[(String, Arg)]) -> PdResult<DateRange> {
    let mut args = DateRange::default();
    let (ambiguous, nonexistent) = localize_args(kwargs)?;
    args.ambiguous = ambiguous;
    args.nonexistent = nonexistent;
    for (name, value) in kwargs {
        match name.as_str() {
            "start" => args.start = endpoint(value)?,
            "end" => args.end = endpoint(value)?,
            "periods" => {
                args.periods = match value {
                    Arg::None => None,
                    Arg::Int(n) => Some(Periods::Int(*n)),
                    Arg::Float(f) => Some(Periods::Float(*f)),
                    Arg::Bool(b) => Some(Periods::Bool(*b)),
                    other => {
                        return Err(PdError::not_implemented(format!("periods={other:?}")));
                    }
                }
            }
            "freq" => {
                args.freq = match value {
                    Arg::None => None,
                    Arg::Str(text) => Some(Freq::Str(text.clone())),
                    Arg::Td(td) => Some(Freq::Timedelta(td.clone())),
                    Arg::Offset(o) => Some(Freq::Offset(o.clone())),
                    other => return Err(PdError::not_implemented(format!("freq={other:?}"))),
                }
            }
            "tz" => args.tz = tz_arg(value)?,
            "normalize" => args.normalize = matches!(value, Arg::Bool(true)),
            "inclusive" => args.inclusive = str_arg(std::slice::from_ref(value), 0)?,
            "unit" => {
                args.unit = match value {
                    Arg::None => None,
                    other => Some(str_arg(std::slice::from_ref(other), 0)?),
                }
            }
            "ambiguous" | "nonexistent" => {}
            other => return Err(PdError::not_implemented(format!("date_range({other}=...)"))),
        }
    }
    Ok(args)
}

/// `pd.date_range(**kwargs)`.
fn date_range_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let kwargs = dict(arg!(call, "kwargs"));
    Ok(date_range_args(&kwargs).and_then(|args| encode_dti(&range::date_range(&args)?)))
}

#[test]
fn date_range() -> Result<(), Error> {
    replay("pandasindex/date_range", date_range_replay)
}

#[test]
fn date_range_beyond_max_len_is_not_ported() {
    // pandas allocates such a range (or fails for lack of memory), so the recorder has no
    // case for it; the port refuses it typed before allocating anything.
    let start = || {
        Some(Endpoint::Value(eos_pandas_time::timestamp::TsInput::Str(
            "2024-01-01".to_owned(),
        )))
    };
    let too_many = i64::try_from(range::MAX_RANGE_LEN).unwrap_or(i64::MAX) + 1;
    let by_periods = DateRange {
        start: start(),
        periods: Some(Periods::Int(too_many)),
        freq: Some(Freq::Str("1s".to_owned())),
        ..DateRange::default()
    };
    let by_span = DateRange {
        start: start(),
        end: Some(Endpoint::Value(eos_pandas_time::timestamp::TsInput::Str(
            "2124-01-01".to_owned(),
        ))),
        freq: Some(Freq::Str("1s".to_owned())),
        ..DateRange::default()
    };
    let by_linspace = DateRange {
        start: start(),
        end: Some(Endpoint::Value(eos_pandas_time::timestamp::TsInput::Str(
            "2024-01-02".to_owned(),
        ))),
        periods: Some(Periods::Int(too_many)),
        ..DateRange::default()
    };
    for args in [by_periods, by_span, by_linspace] {
        let error = range::date_range(&args).err().map(|e| e.class);
        assert_eq!(error, Some("NotImplementedError"));
    }
    let at_most = DateRange {
        start: start(),
        periods: Some(Periods::Int(3)),
        freq: Some(Freq::Str("1s".to_owned())),
        ..DateRange::default()
    };
    assert_eq!(range::date_range(&at_most).ok().map(|i| i.len()), Some(3));
}

// ---------------------------------------------------------------- to_datetime

fn element(arg: Arg) -> PdResult<Element> {
    Ok(match arg {
        Arg::None => Element::None,
        Arg::NaT => Element::NaT,
        Arg::Bool(b) => Element::Bool(b),
        Arg::Int(i) => Element::Int(i),
        Arg::Big(text) => match eos_time::pystr::int(&text) {
            Ok(b) => Element::BigInt(b),
            Err(e) => return Err(PdError::value(format!("bigint {text}: {e}"))),
        },
        Arg::Float(f) => Element::Float(f),
        Arg::Str(s) => Element::Str(s),
        Arg::DateTime(dt) => Element::DateTime(PyDateTime { dt }),
        Arg::Date(d) => Element::Date(d),
        Arg::Ts(t) => Element::Timestamp(t),
        other => return Err(PdError::not_implemented(format!("element {other:?}"))),
    })
}

fn to_datetime_input(desc: &Value) -> Result<PdResult<Input>, Error> {
    let container = desc.get("container")?.as_str()?;
    if container == "scalar" {
        return Ok(decode(desc.get("value")?)?
            .and_then(element)
            .map(Input::Scalar));
    }
    let dtype = desc.get("dtype")?.as_str()?;
    let values = if dtype == "M8" {
        match decode_index(desc.get("values")?)? {
            Ok(IArg::Datetimes(d)) => Values::Datetimes(d),
            Ok(_) => return Err(err("datetime64 values must be a DatetimeIndex")),
            Err(e) => return Ok(Err(e)),
        }
    } else {
        let mut elements = Vec::new();
        for item in desc.get("values")?.as_list()? {
            match decode(item)?.and_then(element) {
                Ok(e) => elements.push(e),
                Err(e) => return Ok(Err(e)),
            }
        }
        match dtype {
            "object" => Values::Objects(elements),
            // `ensure_object` of the `str` dtype: the strings, `NaN` where a value is
            // missing (`None` in the recorded list).
            "str" => Values::Objects(
                elements
                    .into_iter()
                    .map(|e| match e {
                        Element::None => Element::Float(f64::NAN),
                        other => other,
                    })
                    .collect(),
            ),
            "int64" => Values::Ints(
                elements
                    .iter()
                    .map(|e| match e {
                        Element::Int(i) => Ok(*i),
                        _ => Err(err("int64 element")),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            "uint64" => Values::UInts(
                elements
                    .iter()
                    .map(|e| match e {
                        Element::Int(i) => u64::try_from(*i).map_err(|_| err("uint64 element")),
                        Element::BigInt(b) => b
                            .to_i128()
                            .and_then(|v| u64::try_from(v).ok())
                            .ok_or_else(|| err("uint64 element")),
                        _ => Err(err("uint64 element")),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            "float64" => Values::Floats(
                elements
                    .iter()
                    .map(|e| match e {
                        Element::Float(f) => Ok(*f),
                        #[allow(clippy::cast_precision_loss)]
                        Element::Int(i) => Ok(*i as f64),
                        _ => Err(err("float64 element")),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            "bool" => Values::Bools(
                elements
                    .iter()
                    .map(|e| match e {
                        Element::Bool(b) => Ok(*b),
                        _ => Err(err("bool element")),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            other => return Err(err(format!("dtype {other}"))),
        }
    };
    Ok(Ok(match container {
        "list" => match values {
            Values::Objects(e) => Input::List(e),
            _ => return Err(err("a list holds objects")),
        },
        "array" => Input::Array(values),
        "index" => Input::Index(values),
        "series" => Input::Series(values),
        other => return Err(err(format!("container {other}"))),
    }))
}

fn to_datetime_options(kwargs: &[(String, Arg)]) -> PdResult<Options> {
    let mut opts = Options::default();
    for (name, value) in kwargs {
        match (name.as_str(), value) {
            ("errors", Arg::Str(s)) => opts.errors = s.clone(),
            ("utc", Arg::Bool(b)) => opts.utc = *b,
            ("format", Arg::Str(s)) => opts.format = Some(s.clone()),
            ("format", Arg::None) => opts.format = None,
            ("exact", Arg::Bool(b)) => opts.exact = Some(*b),
            ("unit", Arg::Str(s)) => opts.unit = Some(s.clone()),
            (other, v) => {
                return Err(PdError::not_implemented(format!(
                    "to_datetime({other}={v:?})"
                )));
            }
        }
    }
    Ok(opts)
}

fn encode_output(out: &Output) -> PdResult<Value> {
    Ok(match out {
        Output::Scalar(ts) => encode_ts(ts.as_ref()),
        Output::Index(d) => encode_dti(d)?,
        Output::Series(d) => map(vec![
            ("kind", s("Series")),
            ("dtype", s(&d.dtype()?)),
            ("values", encode_dti(d)?),
        ]),
    })
}

/// `pd.to_datetime(arg, **kwargs)`.
fn to_datetime_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let input = match to_datetime_input(call.arg("arg")?)? {
        Ok(i) => i,
        Err(e) => return Ok(Err(e)),
    };
    let kwargs = dict(arg!(call, "kwargs"));
    Ok(to_datetime_options(&kwargs)
        .and_then(|opts| todatetime::to_datetime(&input, &opts))
        .and_then(|out| encode_output(&out)))
}

#[test]
fn to_datetime() -> Result<(), Error> {
    replay_warned("pandasindex/to_datetime", to_datetime_replay)
}

#[test]
fn guess_datetime_format() -> Result<(), Error> {
    replay_warned("pandasindex/guess_datetime_format", |call| {
        let text = match arg!(call, "text") {
            Arg::Str(s) => s,
            other => return Err(err(format!("text {other:?}"))),
        };
        Ok(todatetime::guess_datetime_format(&text).map(|g| g.map_or(Value::Null, Value::Str)))
    })
}

#[test]
fn to_datetime_cache_of_equal_timestamps_with_unequal_hashes_is_not_ported() -> PdResult<()> {
    // pandas' object hash table keeps no hashes: whether it takes two equal values with
    // unequal hashes for one depends on its slots, so the recorder has no such case.
    let ts = |value: i64, reso: Reso, zone: Option<&Zone>| -> PdResult<Element> {
        Ok(Timestamp::from_value_and_reso(value, reso, zone)?
            .map_or(Element::NaT, Element::Timestamp))
    };
    let repeat = |a: Element, b: Element| -> Vec<Element> {
        let mut values = vec![a; 50];
        values.push(b);
        values
    };
    // `utc=True`: the zones of the second pair are mixed.
    let opts = Options {
        utc: true,
        ..Options::default()
    };
    // Year 10000 in seconds and in milliseconds: `hash(self._value)`.
    let far = repeat(
        ts(253_402_300_800, Reso::S, None)?,
        ts(253_402_300_800_000, Reso::Ms, None)?,
    );
    // 2024-10-27 01:30 UTC, in Berlin with `fold=1` (hashed as the first 02:30) and in UTC.
    let berlin = zone::maybe_get_tz(&TzArg::Str("Europe/Berlin".to_owned()))?;
    let utc = zone::maybe_get_tz(&TzArg::Str("UTC".to_owned()))?;
    let instant = 1_729_992_600;
    let fold = repeat(
        ts(instant, Reso::S, berlin.as_ref())?,
        ts(instant, Reso::S, utc.as_ref())?,
    );
    for values in [far, fold] {
        for input in [
            Input::List(values.clone()),
            Input::Array(Values::Objects(values.clone())),
            Input::Index(Values::Objects(values.clone())),
            Input::Series(Values::Objects(values.clone())),
        ] {
            let refused = todatetime::to_datetime(&input, &opts)
                .err()
                .map(|e| e.class);
            assert_eq!(refused, Some("NotImplementedError"));
        }
        // Up to 50 values go without the cache.
        let uncached = todatetime::to_datetime(&Input::List(values[1..].to_vec()), &opts);
        assert!(uncached.is_ok());
    }
    Ok(())
}

// ---------------------------------------------------------------- constructors

/// `DatetimeIndex(list, tz=...)` of a `Timestamp` outside the years 1 to 9999: pandas
/// stores a surrogate year for UTC (1972 for year 10000) and raises "year 10000 is out
/// of range" for other zones; EOS builds its indexes from civil dates. The port refuses
/// it before anything else of the call, so the clock is not read for a "now" after it.
#[test]
fn construct_zoned_index_of_a_timestamp_beyond_python_years_is_not_ported() -> PdResult<()> {
    let ts = |value: i64, zone: Option<&Zone>| -> PdResult<Element> {
        Ok(Timestamp::from_value_and_reso(value, Reso::S, zone)?
            .map_or(Element::NaT, Element::Timestamp))
    };
    let utc = zone::maybe_get_tz(&TzArg::Str("UTC".to_owned()))?;
    // 10000-01-01 and 0000-01-01, naive, and 10000-01-01 in UTC.
    let stamps = [
        ts(253_402_300_800, None)?,
        ts(-62_167_219_200, None)?,
        ts(253_402_300_800, utc.as_ref())?,
    ];
    for stamp in stamps {
        for tz in ["UTC", "Europe/Berlin", "-03:30"] {
            let clock = Clock::Advancing {
                start: 1_718_446_830_123_456,
                step: 1_234_567,
            };
            let ctx = Context::new(TzSource::Bundled, Environ::tz("UTC"), clock);
            let probe = ctx.clone();
            let data = [stamp.clone(), Element::Str("now".to_owned())];
            let arg = TzArg::Str(tz.to_owned());
            let refused = with_context(ctx, || construct::datetime_index(&data, Some(&arg)))
                .err()
                .map(|e| e.class);
            assert_eq!(refused, Some("NotImplementedError"), "{tz}");
            assert_eq!(probe.clock_reads(), 0, "{tz}");
        }
        // Without `tz=` the index holds the value.
        assert!(construct::datetime_index(std::slice::from_ref(&stamp), None).is_ok());
    }
    Ok(())
}

#[test]
fn to_datetime_cache_and_index_of_an_int_beyond_int64_are_not_ported() -> PdResult<()> {
    let big = Element::BigInt(eos_time::pystr::int("9223372036854775808")?);
    let many = vec![big.clone(); 51];
    for errors in ["raise", "coerce"] {
        let opts = Options {
            errors: errors.to_owned(),
            ..Options::default()
        };
        let refused = todatetime::to_datetime(&Input::List(many.clone()), &opts)
            .err()
            .map(|e| e.class);
        assert_eq!(refused, Some("NotImplementedError"), "{errors}");
        // With errors coerced the cache of an array, an `Index` or a `Series` is built of
        // it; with errors raised its conversion raises first (`big int cached ...`).
        if errors == "coerce" {
            for input in [
                Input::Array(Values::Objects(many.clone())),
                Input::Index(Values::Objects(many.clone())),
                Input::Series(Values::Objects(many.clone())),
            ] {
                let refused = todatetime::to_datetime(&input, &opts)
                    .err()
                    .map(|e| e.class);
                assert_eq!(refused, Some("NotImplementedError"));
            }
        }
    }
    let refused = construct::index(std::slice::from_ref(&big))
        .err()
        .map(|e| e.class);
    assert_eq!(refused, Some("NotImplementedError"));
    Ok(())
}

/// A `datetime` as `dtu_target.encode` records it, with its class.
fn encode_datetime(dt: &DateTime) -> PdResult<Value> {
    let zone = dt.tz.clone().map(Zone::Py);
    let mut desc = encode_pydatetime(&dt.n, dt.fold, zone.as_ref())?;
    if let Value::Map(entries) = &mut desc {
        let class = match dt.class {
            DtClass::Stdlib => "stdlib",
            DtClass::Pendulum => "pendulum",
            DtClass::Pydantic => "pydantic",
        };
        entries.insert("class".to_owned(), s(class));
    }
    Ok(desc)
}

fn encode_date(d: &Date) -> Value {
    map(vec![
        ("kind", s("date")),
        ("class", s("stdlib")),
        (
            "fields",
            Value::list([d.year, i64::from(d.month), i64::from(d.day)]),
        ),
    ])
}

/// An element of an object `Index` as the recorder encodes `tolist()`.
fn encode_element(e: &Element) -> PdResult<Value> {
    Ok(match e {
        Element::None => Value::Null,
        Element::NaT => map(vec![("kind", s("NaT"))]),
        Element::Bool(b) => Value::Bool(*b),
        Element::Int(i) => int(*i),
        Element::BigInt(b) => map(vec![("kind", s("bigint")), ("text", s(b.to_string()))]),
        Element::Float(f) => Value::Float(*f),
        Element::Str(text) => s(text),
        Element::DateTime(d) => encode_datetime(&d.dt)?,
        Element::Date(d) => encode_date(d),
        Element::Timestamp(t) => encode_ts(Some(t)),
    })
}

fn encode_index_data(data: &IndexData) -> PdResult<Value> {
    let (dtype, values): (&str, Vec<Value>) = match data {
        IndexData::Datetimes(d) => return encode_dti(d),
        IndexData::Objects(e) => (
            "object",
            e.iter().map(encode_element).collect::<PdResult<_>>()?,
        ),
        IndexData::Strs(v) => (
            "str",
            v.iter()
                .map(|x| x.as_ref().map_or(Value::Float(f64::NAN), s))
                .collect(),
        ),
        IndexData::Bools(v) => ("bool", v.iter().map(|b| Value::Bool(*b)).collect()),
        IndexData::Ints(v) => ("int64", v.iter().map(|i| int(*i)).collect()),
        IndexData::Floats(v) => ("float64", v.iter().map(|f| Value::Float(*f)).collect()),
    };
    Ok(map(vec![
        ("kind", s("Index")),
        ("dtype", s(dtype)),
        ("values", Value::List(values)),
    ]))
}

fn construct_call(call: &Call) -> Result<PdResult<Value>, Error> {
    let how = call.arg("how")?.as_str()?;
    if how == "date" {
        let index = match decode_index(call.arg("data")?)? {
            Ok(IArg::Datetimes(d)) => d,
            Ok(_) => return Err(err("date of a DatetimeIndex")),
            Err(e) => return Ok(Err(e)),
        };
        return Ok(index.date().map(|dates| {
            map(vec![
                ("kind", s("dates")),
                (
                    "values",
                    Value::List(
                        dates
                            .iter()
                            .map(|d| {
                                d.as_ref()
                                    .map_or_else(|| map(vec![("kind", s("NaT"))]), encode_date)
                            })
                            .collect(),
                    ),
                ),
            ])
        }));
    }
    let Arg::List(items) = arg!(call, "data") else {
        return Err(err("data is a list"));
    };
    let elements = match items.into_iter().map(element).collect::<PdResult<Vec<_>>>() {
        Ok(e) => e,
        Err(e) => return Ok(Err(e)),
    };
    let kwargs = dict(arg!(call, "kwargs"));
    Ok(match how {
        "DatetimeIndex" => {
            let tz = match kwarg(&kwargs, "tz").map(tz_arg).transpose() {
                Ok(tz) => tz,
                Err(e) => return Ok(Err(e)),
            };
            construct::datetime_index(&elements, tz.as_ref()).and_then(|d| encode_dti(&d))
        }
        "Index" => construct::index(&elements).and_then(|d| encode_index_data(&d)),
        other => return Err(err(format!("how {other}"))),
    })
}

#[test]
fn construct() -> Result<(), Error> {
    replay_warned("pandasindex/construct", construct_call)
}

// ---------------------------------------------------------------- zones

/// The Python class of a zone object.
fn zone_class(zone: &Zone) -> &'static str {
    match zone {
        Zone::Py(Tz::Zone(z)) if z.class == ZoneClass::Pendulum => "pendulum.tz.timezone.Timezone",
        Zone::Py(Tz::Zone(_)) => "zoneinfo.ZoneInfo",
        Zone::Py(Tz::Fixed(_)) => "pendulum.tz.timezone.FixedTimezone",
        Zone::Py(Tz::Std(_)) => "datetime.timezone",
        Zone::Py(Tz::Core(_)) => "pydantic_core._pydantic_core.TzInfo",
        Zone::DateutilOffset(_) => "dateutil.tz.tz.tzoffset",
    }
}

fn zone_object(zone: Option<&Zone>) -> PdResult<Value> {
    let Some(zone) = zone else {
        return Ok(Value::Null);
    };
    Ok(map(vec![
        ("class", s(zone_class(zone))),
        ("repr", s(zone.repr())),
        ("str", s(zone.str()?)),
    ]))
}

/// `index.tz is index[0].tzinfo`: `None is None` holds, a zone and `None` differ, and
/// two zone objects are one where [`tz::Tz::is`] says so.
fn same_zone(index_tz: Option<&Zone>, element_tz: Option<&Zone>) -> PdResult<bool> {
    match (index_tz, element_tz) {
        (None, None) => Ok(true),
        (Some(Zone::Py(a)), Some(Zone::Py(b))) => Ok(a.is(b)),
        (Some(Zone::DateutilOffset(_)), Some(Zone::DateutilOffset(_))) => Err(
            PdError::not_implemented("the identity of two dateutil offsets"),
        ),
        _ => Ok(false),
    }
}

fn zone_index(
    how: &str,
    tz: &TzArg,
    index: Option<DatetimeIndex>,
    values: Arg,
) -> PdResult<DatetimeIndex> {
    let to_datetime = |utc: bool| -> PdResult<DatetimeIndex> {
        let Arg::List(items) = values else {
            return Err(PdError::not_implemented(
                "to_datetime values must be a list",
            ));
        };
        let elements = items
            .into_iter()
            .map(element)
            .collect::<PdResult<Vec<_>>>()?;
        let opts = Options {
            utc,
            ..Options::default()
        };
        match todatetime::to_datetime(&Input::List(elements), &opts)? {
            Output::Index(d) => Ok(d),
            _ => Err(PdError::not_implemented(
                "to_datetime of a list gives an index",
            )),
        }
    };
    match (how, index) {
        ("date_range", _) => range::date_range(&DateRange {
            start: endpoint(&Arg::Str("2024-03-31 00:00".to_owned()))?,
            periods: Some(Periods::Int(4)),
            freq: Some(Freq::Str("1h".to_owned())),
            tz: tz.clone(),
            ..DateRange::default()
        }),
        ("to_datetime", _) => to_datetime(false),
        ("to_datetime utc", _) => to_datetime(true),
        ("tz_convert", Some(d)) => d.tz_convert(tz),
        ("tz_localize" | "series", Some(d)) => {
            let (ambiguous, nonexistent) = localize_args(&[])?;
            d.tz_localize(tz, &ambiguous, &nonexistent)
        }
        (other, _) => Err(PdError::not_implemented(format!("zone_objects {other}"))),
    }
}

/// The zone objects of an index made by `how` with the zone `tz`.
fn zone_objects_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let how = call.arg("how")?.as_str()?.to_owned();
    let tz = arg!(call, "tz");
    let (index, values) = if how.starts_with("tz_") || how == "series" {
        match decode_index(call.arg("values")?)? {
            Ok(IArg::Datetimes(d)) => (Some(d), Arg::None),
            Ok(_) => return Err(err("values must be a DatetimeIndex")),
            Err(e) => return Ok(Err(e)),
        }
    } else {
        (None, arg!(call, "values"))
    };
    Ok(tz_arg(&tz)
        .and_then(|tz| zone_index(&how, &tz, index, values))
        .and_then(|index| {
            let first = index.get(0)?;
            let element_tz = first.as_ref().and_then(|t| t.tz());
            Ok(map(vec![
                ("index", encode_dti(&index)?),
                ("index_tz", zone_object(index.tz())?),
                ("element_tz", zone_object(element_tz)?),
                (
                    "same_object",
                    Value::Bool(same_zone(index.tz(), element_tz)?),
                ),
            ]))
        }))
}

#[test]
fn zone_objects() -> Result<(), Error> {
    replay("pandasindex/zone_objects", zone_objects_replay)
}

// ---------------------------------------------------------------- pydantic_core.TzInfo

#[test]
fn coretz_index_method() -> Result<(), Error> {
    replay("pandascoretz/index_method", index_method_replay)
}

#[test]
fn coretz_date_range() -> Result<(), Error> {
    replay("pandascoretz/date_range", date_range_replay)
}

#[test]
fn coretz_to_datetime() -> Result<(), Error> {
    replay_warned("pandascoretz/to_datetime", to_datetime_replay)
}

#[test]
fn coretz_construct() -> Result<(), Error> {
    replay_warned("pandascoretz/construct", construct_call)
}

#[test]
fn coretz_zone_objects() -> Result<(), Error> {
    replay("pandascoretz/zone_objects", zone_objects_replay)
}

/// The `object` keys of the `TzInfo` descriptors in `value`, sorted, each once.
fn object_keys(value: &Value, keys: &mut std::collections::BTreeSet<u64>) -> Result<(), Error> {
    match value {
        Value::List(items) => {
            for item in items {
                object_keys(item, keys)?;
            }
        }
        Value::Map(map) => {
            let core = map
                .get("type")
                .is_some_and(|t| t.as_str().is_ok_and(|t| t == "TzInfo"));
            if let (true, Some(k)) = (core, opt(map, "object")) {
                keys.insert(u64::try_from(k.as_i64()?).map_err(|_| err("object below 0"))?);
            }
            for item in map.values() {
                object_keys(item, keys)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The result of `zone_identity` and its zone, `None` for an object index.
fn zone_identity_value(
    how: &str,
    values: Vec<Arg>,
    tz: Option<TzArg>,
) -> PdResult<(Value, Option<Zone>)> {
    let elements = || {
        values
            .iter()
            .cloned()
            .map(element)
            .collect::<PdResult<Vec<_>>>()
    };
    let index = |d: DatetimeIndex| -> PdResult<(Value, Option<Zone>)> {
        Ok((encode_dti(&d)?, d.tz().cloned()))
    };
    let scalar = |t: Option<Timestamp>| (encode_ts(t.as_ref()), t.and_then(|t| t.tz().cloned()));
    let first = values
        .first()
        .ok_or_else(|| PdError::not_implemented("zone_identity of no values"))?;
    match how {
        "DatetimeIndex" => index(construct::datetime_index(&elements()?, tz.as_ref())?),
        "Index" => match construct::index(&elements()?)? {
            IndexData::Datetimes(d) => index(d),
            other => Ok((encode_index_data(&other)?, None)),
        },
        "to_datetime" | "to_datetime utc" => {
            let opts = Options {
                utc: how == "to_datetime utc",
                ..Options::default()
            };
            match todatetime::to_datetime(&Input::List(elements()?), &opts)? {
                Output::Index(d) => index(d),
                _ => Err(PdError::not_implemented(
                    "to_datetime of a list gives an index",
                )),
            }
        }
        "date_range" => index(range::date_range(&DateRange {
            start: endpoint(first)?,
            end: endpoint(values.get(1).unwrap_or(&Arg::None))?,
            freq: Some(Freq::Str("h".to_owned())),
            tz: tz.unwrap_or(TzArg::None),
            ..DateRange::default()
        })?),
        "Timestamp" => {
            let kwargs: Vec<(String, Arg)> = match tz {
                Some(TzArg::Zone(z)) => vec![("tz".to_owned(), Arg::Zone(z))],
                _ => Vec::new(),
            };
            Ok(scalar(new_timestamp(first, &kwargs)?))
        }
        "tz_convert" => {
            let ts = new_timestamp(first, &[])?;
            let target = tz.unwrap_or(TzArg::None);
            let converted = match ts {
                Some(ts) => ts.tz_convert(&target)?,
                None => None,
            };
            Ok(scalar(converted))
        }
        other => Err(PdError::not_implemented(format!("zone_identity {other}"))),
    }
}

/// Which of the `TzInfo` objects passed in (`object` 0, 1, ...) is the zone of the
/// result: the test decoder gives the object `k` the identity `u64::MAX - k`.
fn zone_identity_replay(call: &Call) -> Result<PdResult<Value>, Error> {
    let how = call.arg("how")?.as_str()?.to_owned();
    let mut keys = std::collections::BTreeSet::new();
    object_keys(call.arg("values")?, &mut keys)?;
    object_keys(call.arg("tz")?, &mut keys)?;
    let Arg::List(values) = arg!(call, "values") else {
        return Err(err("values is a list"));
    };
    let tz = match arg!(call, "tz") {
        Arg::None => None,
        other => match tz_arg(&other) {
            Ok(tz) => Some(tz),
            Err(e) => return Ok(Err(e)),
        },
    };
    Ok(zone_identity_value(&how, values, tz).map(|(value, zone)| {
        let is = keys
            .iter()
            .map(|k| {
                Value::Bool(matches!(&zone, Some(Zone::Py(Tz::Core(c))) if c.id == u64::MAX - k))
            })
            .collect();
        map(vec![("value", value), ("is", Value::List(is))])
    }))
}

#[test]
fn coretz_zone_identity() -> Result<(), Error> {
    replay("pandascoretz/zone_identity", zone_identity_replay)
}

#[test]
fn coretz_zone_facts() -> Result<(), Error> {
    replay("pandascoretz/zone_facts", |call| {
        let (Arg::Zone(a), Arg::Zone(b)) = (arg!(call, "a"), arg!(call, "b")) else {
            return Err(err("a and b are zones"));
        };
        Ok(Ok(map(vec![
            (
                "tz_compare",
                Value::Bool(zone::tz_compare(Some(&a), Some(&b))),
            ),
            (
                "tz_compare_reflected",
                Value::Bool(zone::tz_compare(Some(&b), Some(&a))),
            ),
            ("is_utc", Value::Bool(a.is_utc())),
        ])))
    })
}
