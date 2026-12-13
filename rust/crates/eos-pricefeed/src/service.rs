//! Bounded request and response operations common to the price services.
use crate::{DataError, Result};
use eos_pydantic::model::{self, Error};
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::Value;
use eos_requests::{Arguments, Transport};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use std::fmt::Write;
use std::sync::Arc;

pub(crate) fn http(e: eos_requests::Error) -> DataError {
    DataError::new(e.class().name(), e.message())
}

pub(crate) fn get(
    transport: &dyn Transport,
    url: &str,
    args: &Arguments,
    wait: &dyn Fn(u64),
) -> Result<Vec<u8>> {
    for attempt in 1..=3 {
        match eos_requests::get(transport, url, args) {
            Err(e)
                if attempt < 3
                    && (e.is_instance("Timeout") || e.is_instance("ConnectionError")) =>
            {
                wait(2 * attempt)
            }
            result => {
                let response = result.map_err(http)?;
                response.raise_for_status().map_err(http)?;
                return Ok(response.content);
            }
        }
    }
    Err(DataError::runtime("Request failed without an exception"))
}

pub(crate) fn required(
    name: &str,
    fields: impl IntoIterator<Item = (&'static str, Type)>,
) -> Arc<ModelClass> {
    fields
        .into_iter()
        .fold(ModelBuilder::new(name), |builder, (key, ty)| {
            builder.field(key, ty, Field::required())
        })
        .build()
}

// Bound the input before building pydantic values. Objects use a linear key lookup.
pub(crate) fn bounded(body: &[u8]) -> Result<&str> {
    let limit = || DataError::not_supported("price response exceeds input limits");
    if body.len() > 4 * 1024 * 1024 {
        return Err(limit());
    }
    let mut containers = Vec::new();
    let mut quoted = false;
    let mut escape = false;
    let mut count = 0;
    for &byte in body {
        if quoted {
            if escape {
                escape = false
            } else if byte == b'\\' {
                escape = true
            } else if byte == b'"' {
                quoted = false
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => {
                if containers.len() >= 24 {
                    return Err(limit());
                }
                containers.push((byte, 0));
            }
            b']' | b'}' => {
                containers.pop();
            }
            b',' => {
                count += 1;
                if count > 120_000 {
                    return Err(limit());
                }
                if let Some((kind, n)) = containers.last_mut() {
                    *n += 1;
                    if *n >= if *kind == b'{' { 128 } else { 32_768 } {
                        return Err(limit());
                    }
                }
            }
            _ => {}
        }
    }
    std::str::from_utf8(body).map_err(|_| DataError::value("Invalid JSON: invalid unicode"))
}

pub(crate) fn validate(body: &[u8], class: &Arc<ModelClass>, smard: Option<&str>) -> Result<Value> {
    model::model_validate_json(class, bounded(body)?, None).map_err(|mut e| {
        if let Some(kind) = smard {
            // The provider validates bytes. A JSON syntax error retains its original input.
            if let Error::Validation(validation) = &mut e {
                for line in &mut validation.errors {
                    if line.kind.type_name == "json_invalid" {
                        line.input = Value::Bytes(body.to_vec());
                    }
                }
            }
            return DataError::value(format!("SMARD {kind} schema change: {e}"));
        }
        let Error::Validation(validation) = e else {
            return DataError::from_model(e);
        };
        let mut text = String::new();
        for line in validation.errors {
            let path = line
                .loc
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" -> ");
            let _ = writeln!(
                text,
                "Field: {path}\nError: {}\nType: {}",
                line.kind.message(validation.input_type),
                line.kind.type_name
            );
        }
        DataError::value(text)
    })
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    if let Value::Model(model) = value {
        model.get(key).unwrap_or(&Value::None)
    } else {
        &Value::None
    }
}

pub(crate) fn list(value: &Value) -> &[Value] {
    match value {
        Value::List(items) | Value::Tuple(items) => items,
        _ => &[],
    }
}

pub(crate) fn number(value: &Value) -> Result<f64> {
    if let Value::Float(price) = value {
        Ok(*price)
    } else {
        Err(DataError::value("Expected a price"))
    }
}

pub(crate) fn integer(value: &Value) -> Result<i64> {
    if let Value::Int(n) = value
        && let Some(n) = n.as_i64()
    {
        return Ok(n);
    }
    Err(DataError::not_supported("integer outside signed 64 bits"))
}

pub(crate) fn date(input: Input, zone: &str) -> Result<DateTime> {
    if matches!(&input,Input::Str(s) if s.len()>128) {
        return Err(DataError::not_supported("timestamp too long"));
    }
    match to_datetime(&input, &Input::None, &Input::Str(zone.into()), false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DataError::runtime("to_datetime returned text")),
    }
}
