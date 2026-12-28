//! Common operations for the load and PV feeds, including their identical VRM schema.
use eos_data::{DataError, Result};
use eos_pydantic::{
    model,
    schema::ModelClass,
    value::{ModelInstance, Value},
};
use eos_requests::{Arguments, Response, Seconds, Timeout, Transport};
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::{Formatted, Input, to_datetime},
    timedelta::Num,
};
use std::sync::Arc;

/// A bound on update work including generated slots.
pub const MAX_ROWS: usize = 8192;
/// Reject unreasonable answer sizes and nesting *before* building a JSON tree.
/// Count separators outside strings, including those in malformed arrays.
pub fn check_body(body: &[u8]) -> Result<()> {
    if body.len() > 4 * 1024 * 1024 {
        return Err(limit());
    }
    let mut containers = Vec::with_capacity(16);
    let (mut count, mut string, mut escape, mut length) = (0, false, false, 0);
    for &byte in body {
        if string {
            length += 1;
            if length > 16384 && byte != b'"' {
                return Err(limit());
            }
            if escape {
                escape = false
            } else if byte == b'\\' {
                escape = true
            } else if byte == b'"' {
                string = false;
                length = 0;
            }
        } else {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'+' | b'.') {
                length += 1;
                if length > 256 {
                    return Err(limit());
                }
                continue;
            }
            length = 0;
            match byte {
                b'"' => string = true,
                b'[' | b'{' => {
                    if containers.len() == 16 {
                        return Err(limit());
                    }
                    containers.push(1);
                    count += 1
                }
                b']' | b'}' => {
                    containers.pop();
                }
                b',' => {
                    if let Some(size) = containers.last_mut() {
                        *size += 1;
                        if *size > MAX_ROWS {
                            return Err(limit());
                        }
                    }
                    count += 1;
                }
                b':' => count += 1,
                _ => {}
            }
            if count > 160_000 {
                return Err(limit());
            }
        }
    }
    Ok(())
}
/// Typed refusal for excessive inputs.
pub fn limit() -> DataError {
    DataError::value("Forecast exceeds the supported size or range")
}
/// A field of a settings instance, validated response, or JSON object.
pub fn field<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Dict(d) => d.get_str(k),
        Value::Model(m) => m.get(k),
        _ => None,
    }
    .unwrap_or(&Value::None)
}
/// A required field of a settings section.
pub fn section<'a>(m: &'a ModelInstance, k: &str) -> Result<&'a Value> {
    m.get(k)
        .ok_or_else(|| DataError::value(format!("Missing {k} settings")))
}
/// A list field or the empty sequence.
pub fn list(v: &Value) -> &[Value] {
    if let Value::List(items) = v {
        items
    } else {
        &[]
    }
}
/// A numeric field of a validated model.
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Float(f) => Some(*f),
        Value::Int(i) => i.to_f64(),
        Value::Bool(b) => Some(f64::from(*b)),
        _ => None,
    }
}
/// The date-time conversion used by the providers.
pub fn datetime(input: Input, zone: Option<&str>) -> Result<DateTime> {
    let tz = zone.map_or(Input::None, |z| Input::Str(z.into()));
    match to_datetime(&input, &Input::None, &tz, false, false)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::value("Expected datetime")),
    }
}
/// Add elapsed hours, as for the forecast end and hourly updates.
pub fn hours(dt: &DateTime, n: i64) -> Result<DateTime> {
    if n.unsigned_abs() > MAX_ROWS as u64 {
        return Err(limit());
    }
    Ok(dt.add(&Units {
        hours: Num::Int(n),
        ..Units::default()
    })?)
}
/// Headers, timeout and optional JSON body of one GET or POST.
pub fn request(
    t: &dyn Transport,
    url: &str,
    headers: &[(&str, &str)],
    seconds: i64,
    json: Option<Value>,
    failure: Option<&str>,
) -> Result<Response> {
    send(t, url, headers, seconds, json, |e| match failure {
        Some(msg) if e.is_instance("RequestException") => DataError::runtime(msg),
        _ => http_error(e),
    })
}
/// What a provider logs and raises for a request that failed.
pub struct Failure<'a> {
    /// The module of the message below `akkudoktoreos`.
    pub module: &'static str,
    /// The start of the message, before the error of the request.
    pub message: &'a str,
    /// The text of the `RuntimeError`, without the URL.
    pub error: &'a str,
}
/// [`request`] that logs its failure as an error.
pub fn request_logged(
    t: &dyn Transport,
    url: &str,
    headers: &[(&str, &str)],
    seconds: i64,
    json: Option<Value>,
    failure: &Failure<'_>,
) -> Result<Response> {
    send(t, url, headers, seconds, json, |e| {
        if !e.is_instance("RequestException") {
            return http_error(e);
        }
        // The error of a refused header quotes it, and with it the token.
        let text = match e.message().split_once(" in header value: ") {
            Some((reason, _)) if e.is_instance("InvalidHeader") => {
                format!("{reason} in the value of a header")
            }
            _ => e.message().to_owned(),
        };
        eos_log::error!(failure.module, "{}: {text}", failure.message);
        DataError::runtime(failure.error)
    })
}
fn send(
    t: &dyn Transport,
    url: &str,
    headers: &[(&str, &str)],
    seconds: i64,
    json: Option<Value>,
    failed: impl FnOnce(eos_requests::Error) -> DataError,
) -> Result<Response> {
    let method = if json.is_some() { "POST" } else { "GET" };
    let args = Arguments {
        headers: Some(
            headers
                .iter()
                .map(|(k, v)| (k.to_string(), Some(v.to_string())))
                .collect(),
        ),
        timeout: Timeout::both(Seconds::Int(seconds)),
        json,
        ..Default::default()
    };
    let response = eos_requests::request(t, method, url, &args)
        .and_then(|r| {
            r.raise_for_status()?;
            Ok(r)
        })
        .map_err(failed)?;
    check_body(&response.content)?;
    Ok(response)
}
/// Preserve errors propagated by requests, including JSONDecodeError.
pub fn http_error(e: eos_requests::Error) -> DataError {
    DataError::new(e.class().name(), e.message())
}
/// The schema error format of _validate_data, with a final newline only for Akkudoktor.
pub fn validate(class: &Arc<ModelClass>, body: &[u8], trailing: bool) -> Result<Value> {
    check_body(body)?;
    let text =
        std::str::from_utf8(body).map_err(|_| DataError::value("Invalid UTF-8 in forecast"))?;
    model::model_validate_json(class, text, None).map_err(|e| {
        let model::Error::Validation(v) = e else {
            return DataError::from_model(e);
        };
        let mut message = String::new();
        for err in v.errors {
            let path = err
                .loc
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" -> ");
            let msg = err.kind.message(v.input_type);
            message.push_str(&format!(
                "Field: {path}\nError: {msg}\nType: {}\n",
                err.kind.type_name
            ));
            if message.len() > 1_048_576 {
                return limit();
            }
        }
        if !trailing {
            message.pop();
        }
        DataError::value(message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_with_a_line_break_is_not_logged() {
        let transport = eos_requests::Fixtures::from_json("[]").unwrap();
        let failure = Failure {
            module: "prediction.loadvrm",
            message: "Failed to fetch",
            error: "Failed",
        };
        let (result, logged) = eos_log::capture(eos_log::Level::Debug, || {
            let headers = [("Authorization", "Bearer first\nsecond")];
            request_logged(
                &transport,
                "https://a.example",
                &headers,
                30,
                None,
                &failure,
            )
        });
        assert_eq!(result.err().unwrap().message, "Failed");
        assert_eq!(logged.len(), 1);
        assert_eq!(
            logged[0].message,
            "Failed to fetch: Invalid leading whitespace, reserved character(s), or return \
             character(s) in the value of a header"
        );
    }

    #[test]
    fn preflight_counts_only_unquoted_json() {
        assert!(check_body(br#"{"a":"[[[[[[[[[[[[[[[[[[[[[[[[[\"[[[[["}"#).is_ok());
        assert!(check_body(&[b'['; 17]).is_err());
        assert!(check_body(&[b'9'; 257]).is_err());
        let mut body = vec![b'['];
        body.extend([b','; MAX_ROWS]);
        assert!(check_body(&body).is_err());
    }
}
