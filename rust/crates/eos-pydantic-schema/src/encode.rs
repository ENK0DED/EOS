//! Python values as JSON: `to_jsonable_python` of pydantic-core, and the `mode='json'` dump
//! of a default (`encode_default`).

use eos_pydantic::serialize::{DumpOptions, model_dump_json_mode};
use eos_pydantic::value::Value;

use crate::error::SchemaError;
use crate::json::{Json, Object};

/// `to_jsonable_python(value, by_alias=...)`, which is also what
/// `TypeAdapter(type(value)).dump_python(value, mode='json')` returns for the values a
/// default can hold: tuples and sets become lists (a set in its iteration order), an enum
/// member its value, bytes their UTF-8 text, a `Path` or `UUID` its text, a model its dump.
/// Floats keep NaN and the infinities.
///
/// # Errors
///
/// [`SchemaError::UnicodeDecode`] for bytes that are not UTF-8 (pydantic-core raises a
/// `UnicodeDecodeError`; the dump of a default raises a `PydanticSerializationError`
/// instead, which the generator turns into a warning for both);
/// [`SchemaError::Serialization`] for an exception object or an object of an unknown type;
/// [`SchemaError::Unsupported`] for a dict key other than a `str`, `int`, `bool` or
/// `None`.
pub fn to_jsonable(value: &Value, by_alias: bool) -> Result<Json, SchemaError> {
    Ok(match value {
        Value::None => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(int) => Json::Int(int.clone()),
        Value::Float(float) => Json::Float(*float),
        Value::Str(text) => Json::Str(text.clone()),
        Value::Bytes(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Json::str(text),
            Err(error) => return Err(SchemaError::UnicodeDecode(decode_message(bytes, &error))),
        },
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Json::Array(
                items
                    .iter()
                    .map(|item| to_jsonable(item, by_alias))
                    .collect::<Result<_, _>>()?,
            )
        }
        Value::Dict(dict) => {
            let mut object = Object::new();
            for (key, item) in dict.iter() {
                object.insert(dict_key(key)?, to_jsonable(item, by_alias)?);
            }
            Json::Object(object)
        }
        Value::Enum(member) => to_jsonable(member.value(), by_alias)?,
        Value::Model(_) => {
            let options = DumpOptions {
                by_alias,
                ..DumpOptions::default()
            };
            let dumped = model_dump_json_mode(value, &options)
                .map_err(|error| SchemaError::Serialization(error.message))?;
            to_jsonable(&dumped, by_alias)?
        }
        Value::Exception(error) => {
            return Err(SchemaError::Serialization(format!(
                "Unable to serialize unknown type: <class '{}'>",
                error.class
            )));
        }
        Value::Ext(ext) => match ext.0.json_str() {
            Some(text) => Json::Str(text),
            None => {
                return Err(SchemaError::Serialization(format!(
                    "Unable to serialize unknown type: {}",
                    ext.0.class_repr()
                )));
            }
        },
    })
}

/// The text of the `UnicodeDecodeError` pydantic-core raises for bytes that are not UTF-8:
/// the bad bytes start at `valid_up_to` and are `error_len` long, or run to the end of
/// incomplete input; Python's `str()` names one byte by its value, several by their
/// positions.
fn decode_message(bytes: &[u8], error: &std::str::Utf8Error) -> String {
    let start = error.valid_up_to();
    let end = start + error.error_len().unwrap_or(bytes.len() - start);
    match bytes.get(start) {
        Some(byte) if end == start + 1 => format!(
            "'utf-8' codec can't decode byte 0x{byte:02x} in position {start}: invalid utf-8"
        ),
        _ => format!(
            "'utf-8' codec can't decode bytes in position {start}-{}: invalid utf-8",
            end - 1
        ),
    }
}

/// The JSON key of a dict key, as pydantic-core's inference writes it.
fn dict_key(key: &Value) -> Result<String, SchemaError> {
    match key {
        Value::Str(text) => Ok(text.clone()),
        Value::Int(int) => Ok(int.to_string()),
        Value::Bool(true) => Ok("true".to_owned()),
        Value::Bool(false) => Ok("false".to_owned()),
        Value::None => Ok("None".to_owned()),
        other => Err(SchemaError::Unsupported(format!(
            "the dict key {} in a JSON value",
            other.repr()
        ))),
    }
}
