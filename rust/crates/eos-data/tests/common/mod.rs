//! The plain form of `parity/datastandin.py` (`decode`, `encode`, `series_columns`), the
//! process of a call (`ctx` of `parity/targets/datetimeutil.py`) and the record class
//! `ParityRecord`.

#![allow(dead_code)] // each test file uses some of them

use eos_data::error::DataError;
use eos_data::record::RecordClass;
use eos_data::sequence::{DataSequence, SequenceSettings};
use eos_data::series::{Column, Series};
use eos_parity::{Array, Call, Error, Map, Value as Golden};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, Int, Value};
use eos_pydantic_time::objects::{as_datetime, as_duration, from_datetime, from_duration};
use eos_time::context::{Clock, Context, Environ};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime, to_duration};
use eos_time::duration::Duration;
use eos_time::tzdb::TzSource;

/// `START` of the datetimeutil target.
const START: i64 = 1_718_446_830_123_456;

/// The process of `ctx`: frozen clock `now`, pendulum's local zone `local`, `TZ=UTC`.
pub fn context(call: &Call) -> Result<Context, Error> {
    let ctx = call.arg("ctx")?;
    let now = ctx.get("now")?.as_i64()?;
    let mut context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
    context.start_us = START;
    context.pendulum_local = match ctx.get("local")? {
        Golden::Null => None,
        local => Some(local.as_str()?.to_owned()),
    };
    Ok(context)
}

/// A setup error of the test.
pub fn setup(what: impl std::fmt::Display) -> Error {
    Error::Value(format!("setup: {what}"))
}

/// What `f` logs, as `parity/logcapture.py` records it, after its result.
pub fn logged<R>(f: impl FnOnce() -> R) -> (R, Golden) {
    let (result, entries) = eos_log::capture(eos_log::Level::Info, f);
    let messages = entries.into_iter().map(|e| {
        Golden::list([
            Golden::from(e.level.name()),
            Golden::from(e.module),
            Golden::Str(e.message),
        ])
    });
    (result, Golden::list(messages))
}

/// `to_datetime(iso, in_timezone=zone)`.
pub fn datetime(iso: &str, zone: &str) -> Result<DateTime, Error> {
    match to_datetime(
        &Input::Str(iso.to_owned()),
        &Input::None,
        &Input::Str(zone.to_owned()),
        false,
        false,
    ) {
        Ok(Formatted::Value(dt)) => Ok(dt),
        other => Err(setup(format!("to_datetime({iso}, {zone}): {other:?}"))),
    }
}

/// `to_duration(value)`; an error of it is the outcome of the operation.
pub fn duration(value: &Value) -> Result<Duration, DataError> {
    let input = eos_pydantic_time::value::to_input(value)
        .ok_or_else(|| DataError::value("not a duration input"))?;
    match to_duration(&input, &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(t) => Err(DataError::value(t)),
    }
}

/// The value of a golden input (`decode` of `datastandin`): `{"dt": [iso, zone]}` and
/// `{"duration": x}` become objects.
pub fn decode(golden: &Golden) -> Result<Value, Error> {
    Ok(match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(i) => Value::Int(Int::Small(*i)),
        Golden::Float(f) => Value::Float(*f),
        Golden::Str(s) => Value::Str(s.clone()),
        Golden::List(items) => Value::List(items.iter().map(decode).collect::<Result<_, _>>()?),
        Golden::Map(map) => {
            if map.len() == 1 {
                if let Some(spec) = map.get("dt") {
                    return match spec {
                        Golden::Null => Ok(Value::None),
                        spec => {
                            let parts = spec.as_list()?;
                            let (Some(iso), Some(zone)) = (parts.first(), parts.get(1)) else {
                                return Err(setup("dt spec"));
                            };
                            Ok(from_datetime(datetime(iso.as_str()?, zone.as_str()?)?))
                        }
                    };
                }
                if let Some(spec) = map.get("duration") {
                    let inner = decode(spec)?;
                    return Ok(match duration(&inner) {
                        Ok(d) => from_duration(d),
                        // The error is raised again where the operation reads it.
                        Err(_) => Value::Dict(Dict::from_str_pairs(vec![(
                            "bad_duration".to_owned(),
                            inner,
                        )])),
                    });
                }
            }
            let mut pairs = Vec::new();
            for (k, v) in map.iter() {
                pairs.push((k.clone(), decode(v)?));
            }
            Value::Dict(Dict::from_str_pairs(pairs))
        }
        other => return Err(setup(format!("input {}", other.describe()))),
    })
}

/// A decoded date input (`None` stays `None`).
pub fn date_arg(value: &Value) -> Result<Option<DateTime>, Error> {
    match value {
        Value::None => Ok(None),
        other => as_datetime(other)
            .cloned()
            .map(Some)
            .ok_or_else(|| setup("not a date")),
    }
}

/// A decoded duration input; a duration `to_duration` refused raises its error again.
pub fn duration_arg(value: &Value) -> Result<Option<Duration>, DataError> {
    match value {
        Value::None => Ok(None),
        Value::Dict(dict) => {
            let inner = dict
                .get(&Value::Str("bad_duration".into()))
                .cloned()
                .unwrap_or(Value::None);
            Err(duration(&inner)
                .err()
                .unwrap_or_else(|| DataError::value("duration")))
        }
        other => as_duration(other)
            .cloned()
            .map(Some)
            .ok_or_else(|| DataError::value("not a duration")),
    }
}

/// `encode` of a date-time.
pub fn encode_datetime(dt: &DateTime) -> Golden {
    let iso = dt.isoformat('T').unwrap_or_default();
    let tz = dt.timezone_name().map_or(Golden::Null, Golden::Str);
    Golden::map([("dt", Golden::Str(iso)), ("tz", tz)])
}

/// `encode` of a Python value.
pub fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(i)) => Golden::Int(*i),
        Value::Int(big) => Golden::Str(Value::Int(big.clone()).repr()),
        Value::Float(f) => Golden::Float(*f),
        Value::Str(s) => Golden::Str(s.clone()),
        Value::List(items) | Value::Tuple(items) => Golden::list(items.iter().map(encode)),
        Value::Dict(dict) => Golden::map([(
            "dict",
            Golden::list(
                dict.iter()
                    .map(|(k, v)| Golden::list([encode(k), encode(v)])),
            ),
        )]),
        Value::Model(_) => {
            let dumped = eos_pydantic::serialize::model_dump(value, &Default::default())
                .unwrap_or(Value::None);
            Golden::map([("model", encode(&dumped))])
        }
        other => {
            if let Some(dt) = as_datetime(other) {
                return encode_datetime(dt);
            }
            if let Some(d) = as_duration(other) {
                return Golden::map([("duration", Golden::Float(d.total_seconds()))]);
            }
            Golden::map([("repr", Golden::Str(other.repr()))])
        }
    }
}

/// `series_columns(values, dtype)`.
pub fn columns(column: &Column) -> Vec<(&'static str, Golden)> {
    let dtype = column.dtype();
    let values = column.to_values();
    let numeric = values
        .iter()
        .all(|v| matches!(v, Value::None | Value::Float(_) | Value::Int(Int::Small(_))));
    if numeric && !dtype.starts_with("int") {
        #[allow(clippy::cast_precision_loss)]
        let floats: Vec<f64> = values
            .iter()
            .map(|v| match v {
                Value::Float(f) => *f,
                Value::Int(Int::Small(i)) => *i as f64,
                _ => f64::NAN,
            })
            .collect();
        let nones: Vec<bool> = values.iter().map(|v| matches!(v, Value::None)).collect();
        return vec![
            ("dtype", Golden::Str(dtype.to_owned())),
            (
                "float",
                Golden::Array(Array::from_f64(&[floats.len()], &floats)),
            ),
            (
                "none",
                Golden::Array(Array::from_bool(&[nones.len()], &nones)),
            ),
        ];
    }
    vec![
        ("dtype", Golden::Str(dtype.to_owned())),
        ("list", Golden::list(values.iter().map(encode))),
    ]
}

/// `encode` of a series.
pub fn encode_series(series: &Series) -> Golden {
    let mut entries = vec![
        (
            "index",
            Golden::Array(Array::from_i64(&[series.index.len()], &series.index)),
        ),
        (
            "name",
            series.name.clone().map_or(Golden::Null, Golden::Str),
        ),
    ];
    entries.extend(columns(&series.values));
    Golden::map(entries)
}

/// `error(exception)`.
pub fn error(e: &DataError) -> Golden {
    Golden::map([(
        "error",
        Golden::list([Golden::Str(e.class.clone()), Golden::Str(e.py_str())]),
    )])
}

/// `{"ok": value}`.
pub fn ok(value: Golden) -> Golden {
    Golden::map([("ok", value)])
}

/// `ParityRecord` of `parity/datastandin.py` with these configured keys.
pub fn parity_record(configured: Option<Vec<String>>) -> RecordClass {
    RecordClass::new("ParityRecord", configured, &[], |builder| {
        let mut power = Field::default(Value::None);
        power.description = Some("Power (W)".to_owned());
        let mut price = Field::default(Value::None);
        price.json_schema_extra = Some(Value::Dict(Dict::from_str_pairs(vec![(
            "description".to_owned(),
            Value::Str("Price per Wh".to_owned()),
        )])));
        let mut label = Field::default(Value::None);
        label.description = Some("Label text".to_owned());
        builder
            .module("parity.datastandin")
            .qualname("ParityRecord")
            .field("power_w", Type::Optional(Box::new(Type::Float)), power)
            .field("price_wh", Type::Optional(Box::new(Type::Float)), price)
            .field("label", Type::Optional(Box::new(Type::Str)), label)
            .computed_field(
                "price_kwh",
                Type::Optional(Box::new(Type::Float)),
                Some("Price per kWh."),
                |model| match model.get("price_wh") {
                    Some(Value::Float(f)) => Value::Float(f * 1000.0),
                    _ => Value::None,
                },
            )
    })
}

/// The configured keys of a setup.
pub fn configured(setup: &Golden) -> Result<Option<Vec<String>>, Error> {
    match setup.as_map()?.get("configured") {
        None | Some(Golden::Null) => Ok(None),
        Some(list) => Ok(Some(
            list.as_list()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Result<_, _>>()?,
        )),
    }
}

/// A `ParitySequence` for a setup.
pub fn parity_sequence(setup: &Golden) -> Result<DataSequence, Error> {
    let map = setup.as_map()?;
    let mut sequence = DataSequence::new(parity_record(configured(setup)?), "Parity");
    let opt_str = |key: &str| -> Result<Option<String>, Error> {
        match map.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(v) => Ok(Some(v.as_str()?.to_owned())),
        }
    };
    let opt_int = |key: &str| -> Result<Option<i64>, Error> {
        match map.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(v) => Ok(Some(v.as_i64()?)),
        }
    };
    sequence.settings = SequenceSettings {
        timezone: opt_str("timezone")?,
        keep_duration_h: opt_int("keep_duration_h")?,
        autosave_interval_sec: None,
    };
    Ok(sequence)
}

/// The recorded outcomes of a call, for diagnostics: the first that differs.
pub fn first_difference(call: &Call, actual: &[Golden]) -> Option<String> {
    let expected = call.result()?.as_list().ok()?;
    for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
        if let Err(m) = eos_parity::compare_identical(&format!("{} op {i}", call.place()), e, a) {
            return Some(format!("{m:?}"));
        }
    }
    if expected.len() != actual.len() {
        return Some(format!(
            "{} outcomes, {} expected",
            actual.len(),
            expected.len()
        ));
    }
    None
}

/// An empty map, for readability.
pub fn empty() -> Map {
    Map::new()
}
