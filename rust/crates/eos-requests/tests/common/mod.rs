//! Helpers of the replays: arguments of the recorder to Rust values and Rust results
//! to the recorded form.

#![allow(dead_code)]

pub mod server;

use eos_parity::{Error, Value as Golden};
use eos_pydantic::value::{Dict, Int, Value};
use eos_requests::{Arguments, ParamValue, Params, Response, Seconds, Timeout};

/// A JSON-like value of the recorder as a Python value of `eos-pydantic`.
pub fn to_py(golden: &Golden) -> Value {
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(i) => Value::Int(Int::from(*i)),
        Golden::Float(f) => Value::Float(*f),
        Golden::Str(s) => Value::Str(s.clone()),
        Golden::Bytes(b) => Value::Bytes(b.clone()),
        Golden::List(items) => Value::List(items.iter().map(to_py).collect()),
        Golden::Map(map) => {
            let mut dict = Dict::new();
            for (key, value) in map.iter() {
                dict.insert(Value::Str(key.clone()), to_py(value));
            }
            Value::Dict(dict)
        }
        Golden::Array(_) | Golden::NumpyScalar(_) => Value::None,
    }
}

/// A Python value (`json.loads` result) in the recorded form.
pub fn from_py(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(i) => Golden::Int(i.as_i64().unwrap_or(i64::MIN)),
        Value::Float(f) => Golden::Float(*f),
        Value::Str(s) => Golden::Str(s.clone()),
        Value::List(items) | Value::Tuple(items) => {
            Golden::List(items.iter().map(from_py).collect())
        }
        Value::Dict(dict) => Golden::map(dict.iter().map(|(k, v)| {
            let key = match k {
                Value::Str(s) => s.clone(),
                other => other.repr(),
            };
            (key, from_py(v))
        })),
        other => Golden::Str(other.repr()),
    }
}

fn param_value(golden: &Golden) -> Result<ParamValue, Error> {
    Ok(match golden {
        Golden::Null => ParamValue::None,
        Golden::Str(s) => ParamValue::Str(s.clone()),
        Golden::Int(i) => ParamValue::Int(*i),
        Golden::Float(f) => ParamValue::Float(*f),
        Golden::Bool(b) => ParamValue::Bool(*b),
        Golden::List(items) => {
            ParamValue::List(items.iter().map(param_value).collect::<Result<_, _>>()?)
        }
        other => panic!("param value {other:?}"),
    })
}

/// The `options` of a recorded call as the `Arguments` of the port.
pub fn arguments(options: &Golden) -> Result<Arguments, Error> {
    let mut arguments = Arguments::default();
    for (key, value) in options.as_map()?.iter() {
        match key.as_str() {
            "params" => {
                arguments.params = Some(match value {
                    Golden::Str(text) => Params::Text(text.clone()),
                    Golden::Map(map) => Params::Pairs(
                        map.iter()
                            .map(|(k, v)| Ok((k.clone(), param_value(v)?)))
                            .collect::<Result<_, Error>>()?,
                    ),
                    Golden::List(pairs) => Params::Pairs(
                        pairs
                            .iter()
                            .map(|pair| {
                                let [k, v] = pair.as_list()? else {
                                    panic!("a pair");
                                };
                                Ok((k.as_str()?.to_owned(), param_value(v)?))
                            })
                            .collect::<Result<_, Error>>()?,
                    ),
                    other => panic!("params {other:?}"),
                });
            }
            "headers" => {
                let mut headers = Vec::new();
                match value {
                    Golden::Map(map) => {
                        for (name, value) in map.iter() {
                            let value = match value {
                                Golden::Null => None,
                                other => Some(other.as_str()?.to_owned()),
                            };
                            headers.push((name.clone(), value));
                        }
                    }
                    other => panic!("headers {other:?}"),
                }
                arguments.headers = Some(headers);
            }
            "json" => arguments.json = Some(to_py(value)),
            "timeout" => {
                arguments.timeout = match value {
                    Golden::List(pair) => {
                        let [connect, read] = pair.as_slice() else {
                            panic!("timeout {pair:?}");
                        };
                        Timeout::pair(seconds(connect)?, seconds(read)?)
                    }
                    other => match seconds(other)? {
                        Some(both) => Timeout::both(both),
                        None => Timeout::default(),
                    },
                };
            }
            "allow_redirects" => arguments.allow_redirects = Some(value.as_bool()?),
            other => panic!("option {other:?}"),
        }
    }
    Ok(arguments)
}

/// A timeout of the recording: an int, a float or `None`.
fn seconds(value: &Golden) -> Result<Option<Seconds>, Error> {
    Ok(match value {
        Golden::Null => None,
        Golden::Int(i) => Some(Seconds::Int(*i)),
        other => Some(Seconds::Float(other.as_f64()?)),
    })
}

/// Pairs of names and values as recorded (`[[name, value], ...]`).
pub fn pairs(items: &[(String, String)]) -> Golden {
    Golden::list(
        items
            .iter()
            .map(|(n, v)| Golden::list([Golden::from(n.as_str()), Golden::from(v.as_str())])),
    )
}

/// `bytes` or `None`.
pub fn optional_bytes(bytes: Option<&[u8]>) -> Golden {
    bytes.map_or(Golden::Null, |b| Golden::Bytes(b.to_vec()))
}

/// The names of `CLASSES` of the recorder, in its order: what `isinstance` is asked for.
pub const CLASS_NAMES: [&str; 24] = [
    "RequestException",
    "ConnectionError",
    "Timeout",
    "ConnectTimeout",
    "ReadTimeout",
    "HTTPError",
    "TooManyRedirects",
    "InvalidURL",
    "MissingSchema",
    "InvalidSchema",
    "InvalidHeader",
    "InvalidJSONError",
    "JSONDecodeError",
    "ChunkedEncodingError",
    "ContentDecodingError",
    "SSLError",
    "URLError",
    "urllib.HTTPError",
    "ValueError",
    "OSError",
    "UnicodeError",
    "TimeoutError",
    "RuntimeError",
    "TypeError",
];

/// `_exception(error, norm)` of the recorder: class, `isinstance` names, text, status of
/// the response it carries.
pub fn exception(error: &eos_requests::Error, norm: &dyn Fn(&str) -> String) -> Golden {
    Golden::map([
        ("class", Golden::from(error.class().name())),
        (
            "isinstance",
            Golden::list(
                CLASS_NAMES
                    .iter()
                    .filter(|name| error.is_instance(name))
                    .map(|name| Golden::from(*name)),
            ),
        ),
        ("message", Golden::from(norm(error.message()))),
        (
            "response_status",
            error
                .response()
                .map_or(Golden::Null, |r| Golden::Int(i64::from(r.status_code))),
        ),
    ])
}

/// What the port answers for a recorded call: the recorded form, or the reason it refuses
/// (an error of class `Unported` somewhere in the outcome).
pub type Answer = Result<Golden, String>;

/// `_attempt(norm, function)` of the recorder: `{"value": ...}` or `{"raised": ...}`.
///
/// # Errors
///
/// The text of an `Unported` error.
pub fn attempt(
    outcome: Result<Golden, eos_requests::Error>,
    norm: &dyn Fn(&str) -> String,
) -> Answer {
    match outcome {
        Ok(value) => Ok(Golden::map([("value", value)])),
        Err(error) if error.class() == eos_requests::Class::Unported => {
            Err(error.message().to_owned())
        }
        Err(error) => Ok(Golden::map([("raised", exception(&error, norm))])),
    }
}

/// The identity normalization.
pub fn same(text: &str) -> String {
    text.to_owned()
}

/// Replays the calls of a case: each call is compared, unless the port refuses it; the
/// refused calls must be exactly the labels of `refused`.
pub fn replay(
    case: &str,
    refused: &[&str],
    answer: impl Fn(&eos_parity::Call) -> Result<Answer, Error>,
) -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    let mut wrong = Vec::new();
    for call in &eos_parity::Case::load(case)?.calls {
        let listed = refused.contains(&call.label.as_str());
        match answer(call)? {
            Ok(actual) => {
                if listed {
                    wrong.push(format!(
                        "{:?} is answered but listed as refused",
                        call.label
                    ));
                }
                report.add(call.compare_result(actual));
            }
            Err(reason) => {
                if listed {
                    call.skip(&reason);
                } else {
                    wrong.push(format!("{:?} is refused: {reason}", call.label));
                }
            }
        }
    }
    report.finish();
    assert!(wrong.is_empty(), "{case}:\n{}", wrong.join("\n"));
    Ok(())
}

/// Replays the calls of a case whose results are dicts, entry by entry: an entry the port
/// refuses is skipped; the refused entries must be exactly `refused`, each written
/// `"<label>: <entry>"`.
pub fn replay_entries(
    case: &str,
    refused: &[&str],
    answer: impl Fn(&eos_parity::Call) -> Result<Vec<(&'static str, Answer)>, Error>,
) -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    let mut wrong = Vec::new();
    for call in &eos_parity::Case::load(case)?.calls {
        for (key, entry) in answer(call)? {
            let name = format!("{}: {key}", call.label);
            let listed = refused.contains(&name.as_str());
            match entry {
                Ok(actual) => {
                    if listed {
                        wrong.push(format!("{name:?} is answered but listed as refused"));
                    }
                    report.add(call.compare_result_entry(key, actual));
                }
                Err(reason) => {
                    if listed {
                        call.skip_result_entry(key, &reason);
                    } else {
                        wrong.push(format!("{name:?} is refused: {reason}"));
                    }
                }
            }
        }
    }
    report.finish();
    assert!(wrong.is_empty(), "{case}:\n{}", wrong.join("\n"));
    Ok(())
}

/// `_headers(headers, norm)` of the recorder.
pub fn headers(items: &[(String, String)], norm: &dyn Fn(&str) -> String) -> Golden {
    Golden::list(items.iter().map(|(name, value)| {
        Golden::list([Golden::from(name.as_str()), Golden::from(norm(value))])
    }))
}

/// `_response(response, norm)` of the recorder.
pub fn response(response: &Response, norm: &dyn Fn(&str) -> String) -> Answer {
    let request = &response.request;
    Ok(Golden::map([
        ("status_code", Golden::Int(i64::from(response.status_code))),
        ("reason", Golden::from(response.reason.as_str())),
        ("ok", Golden::Bool(response.ok())),
        ("url", Golden::from(norm(&response.url))),
        ("headers", headers(response.headers.items(), norm)),
        ("headers_repr", Golden::from(norm(&response.headers.repr()))),
        (
            "encoding",
            response
                .encoding
                .as_deref()
                .map_or(Golden::Null, Golden::from),
        ),
        ("content", Golden::Bytes(response.content.clone())),
        ("text", attempt(response.text().map(Golden::from), norm)?),
        ("json", attempt(response.json().map(|v| from_py(&v)), norm)?),
        (
            "raise_for_status",
            attempt(response.raise_for_status().map(|()| Golden::Null), norm)?,
        ),
        ("repr", Golden::from(response.repr())),
        (
            "history",
            Golden::list(response.history.iter().map(|item| {
                Golden::list([
                    Golden::Int(i64::from(item.status_code)),
                    Golden::from(norm(&item.url)),
                ])
            })),
        ),
        (
            "request",
            Golden::map([
                ("method", Golden::from(request.method.as_str())),
                ("url", Golden::from(norm(&request.url))),
                ("headers", headers(request.headers.items(), norm)),
                ("headers_repr", Golden::from(norm(&request.headers.repr()))),
                ("body", optional_bytes(request.body.as_deref())),
            ]),
        ),
    ]))
}
