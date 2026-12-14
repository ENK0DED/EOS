//! The shared `predictionabc.py:cache_request` and weather response boundaries.

use crate::weatherabc::{WeatherInputs, datetime};
use eos_cache::cache_in_file::{CacheInFile, Control, Function, Options, Signature};
use eos_cache::digest::Md5;
use eos_cache::filestore::Validity;
use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pyjson;
use eos_data::sequence::DataSequence;
use eos_data::timestamp::Bound;
use eos_data::{DataError, Result};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Params, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;
use std::sync::Arc;

pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Source {
    BrightSky,
    OpenMeteo,
    ClearOutside,
}

impl Source {
    fn class(self) -> &'static str {
        match self {
            Self::BrightSky => "WeatherBrightSky",
            Self::OpenMeteo => "WeatherOpenMeteo",
            Self::ClearOutside => "WeatherClearOutside",
        }
    }
    fn context(self, inputs: &WeatherInputs<'_>) -> PyResult<String> {
        let mut fields = vec![
            (
                "general/latitude".into(),
                inputs.latitude.map_or(Value::None, Value::Float),
            ),
            (
                "general/longitude".into(),
                inputs.longitude.map_or(Value::None, Value::Float),
            ),
        ];
        if !matches!(self, Self::ClearOutside) {
            fields.push((
                "general/timezone".into(),
                inputs.timezone.map_or(Value::None, Value::from),
            ));
            fields.push((
                "prediction/hours".into(),
                inputs.hours.map_or(Value::None, Value::from),
            ));
        }
        let text = pyjson::dumps(
            &Value::Dict(Dict::from_str_pairs(fields)),
            &pyjson::DumpsOptions::default(),
        )?;
        let mut digest = Md5::new();
        digest.update(text.as_bytes());
        Ok(digest.hexdigest())
    }
}

fn http(error: eos_requests::Error) -> PyError {
    PyError::new(error.class().name(), error.message())
}

// The key includes repr(self). Hash the records incrementally, avoiding a single
// copy of the full history. The context hold must be scoped to this same key.
fn cached(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    source: Source,
) -> Result<CacheInFile> {
    let mut digest = Md5::new();
    seq.visit_records(Bound::Start, Bound::End, |row| {
        digest.update(
            row.0
                .try_repr()
                .map_err(|e| DataError::from_value_error(&e))?
                .as_bytes(),
        );
        digest.update(b"\n");
        Ok(())
    })?;
    let class = source.class();
    let context = source.context(inputs).map_err(DataError::from_core)?;
    let ttl = Input::Str("1 hour".into());
    CacheInFile::new(
        Function {
            name: "_request_forecast".into(),
            qualname: format!("{class}._request_forecast"),
            signature: Signature(vec![]),
            code_hash: format!("{class}-v1-{}", digest.hexdigest()),
        },
        Options {
            validity: Validity {
                with_ttl: ttl.clone(),
                ..Validity::default()
            },
            key_context_hold: ttl,
            key_context: Some(Arc::new(move |_, _| Ok(context.clone()))),
            ..Options::default()
        },
    )
    .map_err(DataError::from_core)
}

/// Cache only what _update_data reads. JSON schema checks precede the cache write,
/// while the HTML schema is checked after it, as in the two kinds of request.
pub(crate) fn forecast(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
    source: Source,
    url: &str,
    params: Option<Params>,
) -> Result<Value> {
    let cache = cached(seq, inputs, source)?;
    let control = Control {
        force_update: Some(inputs.force_update),
        ..Control::default()
    };
    let mut parsed = None;
    let value = cache
        .call(inputs.registry, &[], &[], &control, |_, _| {
            let response = eos_requests::get(
                transport,
                url,
                &Arguments {
                    params,
                    timeout: Timeout::both(Seconds::Int(10)),
                    ..Arguments::default()
                },
            )
            .map_err(http)?;
            response.raise_for_status().map_err(http)?;
            if response.content.len() > MAX_BYTES {
                return Err(PyError::value("Weather response exceeds 2 MiB"));
            }
            let bytes = match source {
                Source::OpenMeteo => response.text().map_err(http)?.into_bytes(),
                _ => response.content,
            };
            if !matches!(source, Source::ClearOutside) {
                parsed = Some(decode(source, &bytes)?);
            }
            let now =
                datetime(&Value::None, inputs.timezone).map_err(|e| PyError::value(e.message))?;
            inputs.update_datetime.set(Some(now));
            Ok(Value::Bytes(bytes))
        })
        .map_err(DataError::from_core)?;
    match value {
        Value::Bytes(bytes) if matches!(source, Source::ClearOutside) => Ok(Value::Bytes(bytes)),
        Value::Bytes(bytes) => match parsed {
            Some(v) => Ok(v),
            None => decode(source, &bytes).map_err(DataError::from_core),
        },
        _ => Err(DataError::value("Invalid weather cache entry")),
    }
}

// Bound nesting, object widths (insertion-ordered Python dicts) and total
// container entries before building a Value, also for cached service answers.
fn check_json(bytes: &[u8]) -> PyResult<()> {
    let mut widths = Vec::new();
    let (mut quoted, mut escaped, mut entries) = (false, false, 0);
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                widths.push(0);
                entries += 1;
            }
            b'}' | b']' => {
                widths.pop();
            }
            b',' => entries += 1,
            b':' => {
                if let Some(count) = widths.last_mut() {
                    *count += 1;
                    if *count > 256 {
                        return Err(PyError::value("Weather object exceeds 256 fields"));
                    }
                }
            }
            _ => {}
        }
        if widths.len() > 16 || entries > 131_072 {
            return Err(PyError::value("Weather JSON exceeds structural limits"));
        }
    }
    Ok(())
}

pub(crate) fn decode(source: Source, bytes: &[u8]) -> PyResult<Value> {
    if bytes.len() > MAX_BYTES {
        return Err(PyError::value("Weather response exceeds 2 MiB"));
    }
    check_json(bytes)?;
    let text = std::str::from_utf8(bytes)
        .map_err(|e| PyError::new("UnicodeDecodeError", e.to_string()))?;
    let data = pyjson::loads(text.trim_start_matches('\u{feff}'))?;
    let (key, message) = match source {
        Source::BrightSky => (
            "weather",
            "BrightSky schema change. `wheather`expected to be part of BrightSky data",
        ),
        Source::OpenMeteo => (
            "hourly",
            "Open-Meteo schema change. `hourly` expected to be part of Open-Meteo data",
        ),
        Source::ClearOutside => return Err(PyError::value("Expected JSON weather source")),
    };
    match data {
        Value::Dict(mut dict) if dict.get_str(key).is_some() => dict
            .remove(&Value::from(key))
            .ok_or_else(|| PyError::value("Missing weather data")),
        Value::Dict(_) | Value::List(_) | Value::Str(_) => {
            Err(PyError::value(format!("{message}: {}.", data.repr())))
        }
        _ => Err(PyError::type_error(format!(
            "argument of type '{}' is not iterable",
            data.type_name()
        ))),
    }
}

pub(crate) fn object(value: &Value) -> Result<&Dict> {
    match value {
        Value::Dict(d) => Ok(d),
        Value::List(_) => Err(DataError::type_error(
            "list indices must be integers or slices, not str",
        )),
        Value::Str(_) => Err(DataError::type_error(
            "string indices must be integers, not 'str'",
        )),
        _ => Err(DataError::type_error(format!(
            "'{}' object is not subscriptable",
            value.type_name()
        ))),
    }
}

/// Apply the correction before the assignment validator. A factor of 1 in
/// Python preserves numeric strings, but a float factor rejects strings.
pub(crate) fn scaled(value: &Value, factor: f64) -> Result<Value> {
    if matches!(value, Value::None) || factor == 1.0 {
        return Ok(value.clone());
    }
    let number = match value {
        Value::Float(x) => *x,
        Value::Int(i) => i
            .to_f64()
            .ok_or_else(|| DataError::new("OverflowError", "int too large to convert to float"))?,
        Value::Bool(b) => f64::from(*b),
        Value::Str(_) | Value::List(_) => {
            return Err(DataError::type_error(
                "can't multiply sequence by non-int of type 'float'",
            ));
        }
        _ => {
            return Err(DataError::type_error(format!(
                "unsupported operand type(s) for *: '{}' and 'float'",
                value.type_name()
            )));
        }
    };
    Ok(Value::Float(number * factor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_limits_precede_deserialization_and_ignore_quoted_delimiters() {
        assert!(check_json(br#"{"message":"\":{[[]]}"}"#).is_ok());
        assert!(check_json(b"[[[[[[[[[[[[[[[[[").is_err());
        assert!(decode(Source::OpenMeteo, b"\xff").is_err());
        let wide = format!("{{{}null}}", r#""a":1,"#.repeat(257));
        assert!(check_json(wide.as_bytes()).is_err());
    }
}
