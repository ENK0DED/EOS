//! core/pydantic.py:PydanticDateTimeSeries at the boundary of eos-data's UTC series.

use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::pydantic_base_model;
use eos_data::import::naive_input_timezone;
use eos_data::series::{Column, Series};
use eos_data::timestamp::{datetime_utc, instant_us, parse_datetime, parse_datetime_in};
use eos_data::{DataError, Result};
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_pydantic_time::zones::zoneinfo_key_validator;
use eos_time::tz::TzArg;

/// Normalize the keys to UTC during validation, collapsing aliases of the same
/// instant before dtype conversion. Rendering them in tz and parsing back would
/// preserve those same instants (including both sides of a DST fold). A key without an
/// offset is a local time of `naive_input_timezone`, whatever tz is.
fn normalize(data: &Value) -> Result<Value> {
    let Value::Dict(items) = data else {
        return Err(DataError::type_error("Expected series data"));
    };
    let zone = naive_input_timezone();
    let mut result = Dict::new();
    for (key, value) in items.iter() {
        let key = key
            .as_str_like()
            .ok_or_else(|| DataError::type_error("Expected timestamp text"))?;
        let date =
            parse_datetime_in(key, zone.as_deref())?.in_timezone(&TzArg::Name("UTC".into()))?;
        result.insert(Value::from(date.to_iso8601_string()?), value.clone());
    }
    Ok(Value::Dict(result))
}

pub(super) fn model() -> Type {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    Type::Model(
        MODEL
            .get_or_init(|| {
                pydantic_base_model("PydanticDateTimeSeries")
                    .module("akkudoktoreos.core.pydantic")
                    .field(
                        "data",
                        Type::Dict(Box::new(Type::Str), Box::new(Type::Any)),
                        Field::required(),
                    )
                    .field("dtype", Type::Str, Field::default("float64"))
                    .field("tz", Type::optional(Type::Str), Field::default(Value::None))
                    .field_validator(
                        &["data"],
                        "validate_datetime_index",
                        FieldValidatorFn::After(Arc::new(|value, _| {
                            normalize(value).map_err(|e| {
                                FnError::Value(format!("Invalid datetime string in index: {e}"))
                            })
                        })),
                    )
                    .field_validator(&["tz"], "validate_timezone", zoneinfo_key_validator())
                    .build()
            })
            .clone(),
    )
}

fn float(value: &Value) -> Result<f64> {
    match value {
        Value::None => Ok(f64::NAN),
        Value::Float(x) => Ok(*x),
        Value::Int(i) => i
            .to_f64()
            .ok_or_else(|| DataError::new("OverflowError", "int too large to convert to float")),
        Value::Bool(b) => Ok(f64::from(*b)),
        other => Err(DataError::type_error(format!(
            "float() argument must be a string or a real number, not '{}'",
            other.type_name()
        ))),
    }
}

/// `to_series()` of the request with the dtype the endpoint sets: a measurement is a
/// number, whatever the request says. One text makes the column "object", so the other
/// values are kept. The full column is converted before the first write.
pub(super) fn to_series(input: &Value) -> Result<Series> {
    let invalid = || DataError::type_error("Expected PydanticDateTimeSeries");
    let Value::Model(model) = input else {
        return Err(invalid());
    };
    let Some(Value::Dict(data)) = model.get("data") else {
        return Err(invalid());
    };
    let index = data
        .iter()
        .map(|(key, _)| instant_us(&parse_datetime(key.as_str_like().ok_or_else(invalid)?)?))
        .collect::<Result<Vec<_>>>()?;
    let values: Vec<&Value> = data.iter().map(|(_, value)| value).collect();
    let column = if values.iter().any(|value| matches!(value, Value::Str(_))) {
        Column::Object(values.into_iter().cloned().collect())
    } else {
        Column::Float(values.into_iter().map(float).collect::<Result<_>>()?)
    };
    Ok(Series::new(None, index, column))
}

/// from_series renders every non-empty measurement index in UTC. The special
/// date_time column contains dates as values as well as in the index.
pub(super) fn from_series(series: Series) -> Result<Value> {
    let mut data = Dict::new();
    let mut dtype = series.values.dtype().to_owned();
    for (i, us) in series.index.iter().enumerate() {
        let key = datetime_utc(*us)?.to_iso8601_string()?;
        let mut value = series
            .values
            .get(i)
            .ok_or_else(|| DataError::runtime("Incomplete series"))?;
        if let Some(dt) = as_datetime(&value) {
            let zone = dt
                .timezone()
                .and_then(|z| z.pendulum_name())
                .unwrap_or_else(|| "UTC".into());
            dtype = format!("datetime64[us, {zone}]");
            value = Value::from(dt.to_iso8601_string()?);
        }
        data.insert(Value::Str(key), value);
    }
    let tz = if data.is_empty() {
        Value::None
    } else {
        Value::from("UTC")
    };
    Ok(Value::Dict(Dict::from_str_pairs(vec![
        ("data".into(), Value::Dict(data)),
        ("dtype".into(), Value::Str(dtype)),
        ("tz".into(), tz),
    ])))
}
