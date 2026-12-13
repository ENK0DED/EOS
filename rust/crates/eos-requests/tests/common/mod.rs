//! Helpers of the replays: arguments of the recorder to Rust values and Rust results
//! to the recorded form.

#![allow(dead_code)]

use eos_parity::{Error, Value as Golden};
use eos_pydantic::value::{Dict, Int, Value};
use eos_requests::{Arguments, ParamValue, Params};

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
            _ => {}
        }
    }
    Ok(arguments)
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
