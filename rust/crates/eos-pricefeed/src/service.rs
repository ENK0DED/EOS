//! Bounded request and response operations common to the price services.
use crate::{DataError, Result};
use eos_pydantic::errors::ValidationError;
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

/// Request with three attempts. `failed` logs an attempt the service did not answer.
pub(crate) fn get(
    transport: &dyn Transport,
    url: &str,
    args: &Arguments,
    wait: &dyn Fn(u64),
    failed: impl Fn(u64, &str),
) -> Result<Vec<u8>> {
    let mut attempt = 1;
    loop {
        let error = match eos_requests::get(transport, url, args) {
            Err(e) if e.is_instance("Timeout") || e.is_instance("ConnectionError") => http(e),
            result => {
                let response = result.map_err(http)?;
                response.raise_for_status().map_err(http)?;
                return Ok(response.content);
            }
        };
        failed(attempt, &error.message);
        if attempt == 3 {
            return Err(error);
        }
        wait(2 * attempt);
        attempt += 1;
    }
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

/// The service of an answer, which names it in the message about an unexpected answer.
#[derive(Clone, Copy)]
pub(crate) enum Service {
    Akkudoktor,
    EnergyCharts,
    /// With the kind of the answer.
    Smard(&'static str),
    Tibber,
}

/// The places and reasons of the errors, without the rejected values.
fn places(validation: &ValidationError) -> String {
    let mut text = String::new();
    for line in &validation.errors {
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
    text
}

/// The error holds the text of pydantic with the rejected values, as in the reference. The
/// reference logs the same text; the log of this port names places and reasons only.
fn smard_error(kind: &str, mut error: Error, body: &[u8]) -> DataError {
    if let Error::Validation(validation) = &mut error {
        // The provider validates bytes. A JSON syntax error retains its original input.
        for line in &mut validation.errors {
            if line.kind.type_name == "json_invalid" {
                line.input = Value::Bytes(body.to_vec());
            }
        }
        eos_log::error!(
            "prediction.elecpricesmard",
            "SMARD {kind} schema change: {}",
            places(validation)
        );
    } else {
        eos_log::error!("prediction.elecpricesmard", "SMARD {kind} schema change");
    }
    DataError::value(format!("SMARD {kind} schema change: {error}"))
}

pub(crate) fn validate(body: &[u8], class: &Arc<ModelClass>, service: Service) -> Result<Value> {
    model::model_validate_json(class, bounded(body)?, None).map_err(|e| {
        if let Service::Smard(kind) = service {
            return smard_error(kind, e, body);
        }
        let Error::Validation(validation) = e else {
            return DataError::from_model(e);
        };
        let text = places(&validation);
        let (module, name) = match service {
            Service::Tibber => ("prediction.elecpricetibber", "Tibber"),
            Service::Akkudoktor => ("prediction.elecpriceakkudoktor", "Akkudoktor"),
            _ => ("prediction.elecpriceenergycharts", "Energy-Charts"),
        };
        eos_log::error!(module, "{name} schema change: {text}");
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

/// The one-hour request cache of predictionabc.py. The provider owns validation,
/// so cache only a successful answer, and revalidate the bytes read from disk.
/// The registry supplies the folder and holds the key-context state across updates.
pub(crate) fn cached<T>(
    inputs: &mut crate::elecpriceabc::PriceInputs<'_>,
    provider: &str,
    start_date: Option<&str>,
    context: String,
    fetch: impl FnOnce(&mut crate::elecpriceabc::PriceInputs<'_>) -> Result<Vec<u8>>,
    validate: fn(&[u8]) -> Result<T>,
) -> Result<T> {
    let cache = RequestCache {
        registry: inputs.cache,
        force_update: inputs.force_update,
        context,
    };
    let (parsed, fresh) = cache.bytes(provider, start_date, || fetch(inputs), validate)?;
    if fresh && provider != crate::elecpricesmard::PROVIDER_ID {
        inputs.fetched()?;
    }
    Ok(parsed)
}

/// One invocation of predictionabc.py:cache_request, including its setting-specific key.
/// Request arguments distinguish independent calls within a provider.
#[derive(Default)]
pub struct RequestCache<'a> {
    /// Shared file cache. None bypasses caching for standalone provider calls.
    pub registry: Option<&'a eos_cache::coreabc::Registry>,
    /// Refresh the cached response even if its one-hour TTL has not elapsed.
    pub force_update: bool,
    /// Settings affecting the response, e.g. prediction::request_config_context.
    pub context: String,
}

impl RequestCache<'_> {
    /// Validate before caching, then validate again on cache reads.
    /// The flag distinguishes a fresh response from a hit for update_datetime.
    pub fn bytes<T>(
        self,
        provider: &str,
        arguments: Option<&str>,
        fetch: impl FnOnce() -> Result<Vec<u8>>,
        validate: fn(&[u8]) -> Result<T>,
    ) -> Result<(T, bool)> {
        let mut fresh = None;
        let result = self.value(provider, arguments, || {
            let body = fetch()?;
            fresh = Some(validate(&body)?);
            Ok(Value::Bytes(body))
        })?;
        if let Some(parsed) = fresh {
            return Ok((parsed, true));
        }
        let Value::Bytes(bytes) = result else {
            return Err(DataError::value("invalid cached price response"));
        };
        Ok((validate(&bytes)?, false))
    }

    /// Cache an already validated response, calling fetch only on a miss or forced update.
    pub fn value(
        self,
        provider: &str,
        start_date: Option<&str>,
        fetch: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        use eos_cache::{
            cache_in_file::{CacheInFile, Control, Function, Options, Signature},
            filestore::Validity,
        };
        use eos_coremodel::error::{PyError, class_name};
        let Some(registry) = self.registry else {
            return fetch();
        };
        let context = self.context;
        let function = Function {
            name: "_request_forecast".into(),
            qualname: format!("{provider}._request_forecast"),
            signature: Signature(Vec::new()),
            code_hash: format!("pricefeed-v1:{provider}:{start_date:?}"),
        };
        let ttl = Input::Str("1 hour".into());
        let options = Options {
            validity: Validity {
                with_ttl: ttl.clone(),
                ..Validity::default()
            },
            key_context: Some(Arc::new(move |_, _| Ok(context.clone()))),
            key_context_hold: ttl,
            ..Options::default()
        };
        let control = Control {
            force_update: Some(self.force_update),
            ..Control::default()
        };
        let convert = |e: PyError| DataError::new(e.class, e.message);
        let cache = CacheInFile::new(function, options).map_err(convert)?;
        cache
            .call(registry, &[], &[], &control, |_, _| {
                fetch().map_err(|e| PyError::new(class_name(&e.class), e.message))
            })
            .map_err(convert)
    }
}
