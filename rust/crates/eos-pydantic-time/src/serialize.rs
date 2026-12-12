//! The JSON dumps and the error JSON of models that hold values of this crate, with the
//! errors pydantic-core 2.50.5 raises where it cannot write one of them.
//!
//! `eos-pydantic` asks an object for its JSON text with `ExtObject::json_str`, which has
//! no error channel: `None` counts as a type it does not know (the `str` fallback in
//! `ValidationError.json()`, "Unable to serialize unknown type" in a dump). pydantic-core
//! raises instead ([`crate::objects::json_failure`]): a `ValueError` for a duration
//! subclass beyond 999999999 days, a `PanicException` for an offset that speedate cannot
//! write. These functions look for such a value first, in the order pydantic-core writes
//! the values, and otherwise return what `eos-pydantic` returns. The scan is a stopgap
//! until `eos-pydantic` serializes the objects of this crate in its own dump, and it
//! differs from pydantic-core in three ways (each with its recorded case, see "What the
//! rebase round must close" in `rust/PORTING.md`):
//!
//! - the JSON dumps run `model_dump` for the scan and then dump again, so a field
//!   serializer runs twice;
//! - a value `eos-pydantic` cannot write before the failing one is not reported: the
//!   failure of this crate wins, where pydantic-core reports the earlier value;
//! - the error JSON scans the attributes of a model input, not what its field serializers
//!   write.

use eos_pydantic::errors::ValidationError;
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{ModelInstance, Value};

use crate::objects::{JsonFailure, json_failure};

/// The first value inside `value`, in the order pydantic-core's inference serializer
/// writes them (items in order, a key before its value, the fields of a model before its
/// extra), that cannot be written as JSON.
#[must_use]
pub fn first_failure(value: &Value) -> Option<JsonFailure> {
    match value {
        Value::Ext(object) => json_failure(object.0.as_ref()),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            items.iter().find_map(first_failure)
        }
        Value::Dict(dict) => dict
            .iter()
            .find_map(|(key, item)| first_failure(key).or_else(|| first_failure(item))),
        Value::Model(model) => model_failure(model),
        _ => None,
    }
}

fn model_failure(model: &ModelInstance) -> Option<JsonFailure> {
    model
        .dict
        .iter()
        .chain(model.extra.iter().flatten())
        .find_map(|(_, item)| first_failure(item))
}

/// The error of a failure, as `model_dump_json` raises it: `PydanticSerializationError`
/// with the `ValueError`, or the panic.
fn dump_json_error(failure: JsonFailure) -> SerializationError {
    match failure {
        JsonFailure::Value(message) => SerializationError {
            class: "PydanticSerializationError",
            message: format!("Error serializing to JSON: ValueError: {message}"),
        },
        JsonFailure::Panic(message) => SerializationError {
            class: "PanicException",
            message,
        },
    }
}

/// `model.model_dump_json(...)`: the failure of a value of this crate in `model_dump()`
/// (after the field serializers, which may turn such a value into text), else
/// `eos_pydantic::serialize::model_dump_json`.
///
/// # Errors
///
/// `PydanticSerializationError` ("Error serializing to JSON: ValueError:
/// duration_days_too_large"), `PanicException`, and the errors of `eos-pydantic`.
pub fn model_dump_json(
    instance: &Value,
    options: &DumpOptions,
    indent: Option<usize>,
) -> Result<String, SerializationError> {
    let dump = serialize::model_dump(instance, options)?;
    if let Some(failure) = first_failure(&dump) {
        return Err(dump_json_error(failure));
    }
    serialize::model_dump_json(instance, options, indent)
}

/// `model.model_dump(mode="json", ...)`: as [`model_dump_json`], but pydantic-core raises
/// the `ValueError` itself.
///
/// # Errors
///
/// `ValueError` ("duration_days_too_large"), `PanicException`, and the errors of
/// `eos-pydantic`.
pub fn model_dump_json_mode(
    instance: &Value,
    options: &DumpOptions,
) -> Result<Value, SerializationError> {
    let dump = serialize::model_dump(instance, options)?;
    match first_failure(&dump) {
        Some(JsonFailure::Value(message)) => Err(SerializationError {
            class: "ValueError",
            message,
        }),
        Some(JsonFailure::Panic(message)) => Err(SerializationError {
            class: "PanicException",
            message,
        }),
        None => serialize::model_dump_json_mode(instance, options),
    }
}

/// `ValidationError.json()`: the failure of a value of this crate in the input or the
/// context of an error (in the order of the errors, the input before the context), else
/// `eos_pydantic::errors::ValidationError::json`.
///
/// # Errors
///
/// `ValueError` ("Error serializing ValidationError to JSON: ValueError:
/// duration_days_too_large"), `PanicException`, and the `ValueError` of `eos-pydantic`.
pub fn error_json(error: &ValidationError) -> Result<String, SerializationError> {
    let failure = error.errors.iter().find_map(|line| {
        first_failure(&line.input).or_else(|| {
            line.kind
                .ctx
                .iter()
                .find_map(|(_, value)| first_failure(value))
        })
    });
    match failure {
        Some(JsonFailure::Value(message)) => Err(SerializationError {
            class: "ValueError",
            message: format!("Error serializing ValidationError to JSON: ValueError: {message}"),
        }),
        Some(JsonFailure::Panic(message)) => Err(SerializationError {
            class: "PanicException",
            message,
        }),
        None => error.json().map_err(|e| SerializationError {
            class: "ValueError",
            message: e.message,
        }),
    }
}
