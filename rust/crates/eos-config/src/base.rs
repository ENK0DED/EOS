//! Helpers of the declarations and of the instances of this crate.

use std::sync::Arc;

use eos_pydantic::errors::ErrorKind;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{ModelBuilder, ModelClass};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};

/// `class <name>(SettingsBaseModel)` with its module and docstring.
#[must_use]
pub fn settings_model(name: &str, module: &str, doc: &str) -> ModelBuilder {
    eos_commonsettings::configabc::settings_model(name, module, doc)
}

/// `instance.<name>` of a computed field (a property): its function called.
///
/// # Errors
///
/// What the property raises; `AttributeError` where the class has no such property.
pub fn computed(instance: &ModelInstance, name: &str) -> Result<Value, PyErrorValue> {
    match instance.class.computed.iter().find(|c| c.name == name) {
        Some(field) => (field.func)(instance),
        None => Err(PyErrorValue {
            class: "AttributeError".to_owned(),
            message: format!("'{}' object has no attribute '{name}'", instance.class.name),
        }),
    }
}

/// `Class()`: a new instance of a model from no input.
///
/// # Errors
///
/// The `ValidationError` of a required field (as an exception), what a validator raises.
pub fn new_instance(class: &Arc<ModelClass>) -> Result<Value, PyErrorValue> {
    model::model_validate(class, &Value::Dict(Dict::new()), None).map_err(model_error)
}

/// A model error as the exception Python raises.
#[must_use]
pub fn model_error(error: ModelError) -> PyErrorValue {
    match error {
        ModelError::Validation(error) => PyErrorValue {
            class: "ValidationError".to_owned(),
            message: error.to_string(),
        },
        ModelError::Raised(error) => error,
    }
}

/// What a validator function that raised `error` gives, as pydantic-core's `convert_err`
/// converts it: a `ValueError` (and its subclasses) becomes a `value_error` that keeps the
/// class in `ctx.error`; any other exception propagates.
#[must_use]
pub fn raised(error: PyErrorValue) -> FnError {
    if matches!(
        error.class.as_str(),
        "ValueError"
            | "JSONDecodeError"
            | "UnicodeError"
            | "UnicodeEncodeError"
            | "ThermalReferenceError"
    ) {
        FnError::Known(Box::new(ErrorKind::new(
            "value_error",
            vec![("error", Value::Exception(error))],
        )))
    } else {
        FnError::Other(error)
    }
}

/// `{"description": ...}` and, where given, `"examples"`: a `json_schema_extra`.
#[must_use]
pub fn extra(description: &str, examples: Option<Vec<Value>>) -> Value {
    let mut pairs = vec![("description".to_owned(), Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples".to_owned(), Value::List(examples)));
    }
    Value::Dict(Dict::from_str_pairs(pairs))
}

/// `getattr(value, name)` of a model, `value.get(name)` of a dict.
#[must_use]
pub fn attr<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Model(model) => model.get(name),
        Value::Dict(dict) => dict.get_str(name),
        _ => None,
    }
}
