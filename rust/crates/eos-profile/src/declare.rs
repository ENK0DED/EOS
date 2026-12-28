//! Helpers of the model declarations and of the typed views of validated documents.

use std::sync::Arc;

use eos_pydantic::schema::{Config, Extra, FieldValidatorFn, ModelBuilder, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};

use crate::Error;

/// `akkudoktoreos/core/pydantic.py:PydanticBaseModel.model_config`, with `extra="forbid"`
/// of `ProfileBaseModel` (`SettingsBaseModel` and `ProfileDocument[X]` add nothing).
pub(crate) fn profile_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        extra: Extra::Forbid,
        ..Config::default()
    }
}

/// The value of `PydanticBaseModel._uuid` (`str(uuid.uuid4())`): random in the reference.
///
/// Every instance gets this fixed UUID; no case records the random one.
///
/// DIFFERS from the reference until `eos-coremodel` gives each instance its own UUID:
/// two validations of the same document compare unequal in Python (`==` compares the
/// private attributes, `hash()` is `hash(_uuid)`) and equal here (`rust/PORTING.md`,
/// "Device profiles", "Documents and models").
pub const UUID_PLACEHOLDER: &str = "00000000-0000-4000-8000-000000000000";

/// `__module__` of the classes of `profilestore.py`.
pub const PROFILESTORE_MODULE: &str = "akkudoktoreos.devices.profile.profilestore";
/// `__module__` of the classes of `batteryprofile.py`.
pub const BATTERYPROFILE_MODULE: &str = "akkudoktoreos.devices.profile.batteryprofile";
/// `__module__` of the classes of `inverterprofile.py`.
pub const INVERTERPROFILE_MODULE: &str = "akkudoktoreos.devices.profile.inverterprofile";

/// A model of `ProfileBaseModel` in `module`: its configuration and the private `_uuid`.
pub(crate) fn profile_model(module: &str, name: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .module(module)
        .config(profile_base_config())
        .private_attr("_uuid", || Value::from(UUID_PLACEHOLDER))
}

/// `{"description": ..., "examples": [...]}` of `json_schema_extra`.
pub(crate) fn extra(description: &str, examples: Option<Vec<Value>>) -> Value {
    let mut pairs = vec![("description".to_owned(), Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples".to_owned(), Value::List(examples)));
    }
    Value::Dict(Dict::from_str_pairs(pairs))
}

/// A list of floats.
pub(crate) fn floats_value(values: &[f64]) -> Value {
    Value::List(values.iter().map(|v| Value::Float(*v)).collect())
}

/// A list of ints.
pub(crate) fn ints_value(values: &[i64]) -> Value {
    Value::List(values.iter().map(|v| Value::from(*v)).collect())
}

/// `Literal[...]` of strings.
pub(crate) fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

/// `ValueError(message)` of a validator.
pub(crate) fn value_error(message: impl Into<String>) -> FnError {
    FnError::Value(message.into())
}

/// An after validator of a field.
pub(crate) fn after(
    func: impl Fn(&Value) -> Result<(), FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(move |value, _| {
        func(value).map(|()| value.clone())
    }))
}

/// An after validator of a model.
pub(crate) fn model_after(
    func: impl Fn(&Value) -> Result<(), FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| {
        func(model).map(|()| model.clone())
    }))
}

// --------------------------------------------------------------------------------------
// Reading validated values
// --------------------------------------------------------------------------------------
//
// The validators and the typed views only see values that validation produced, so the
// shapes below always hold. Where one does not, the readers return a neutral value (the
// validators) or `Error::Undefined` (the views) instead of panicking.

/// A float of a validated float field (an int where pydantic kept one).
pub(crate) fn float_of(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        Value::Int(int) => int.to_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        _ => None,
    }
}

/// The items of a list or tuple, empty for anything else.
pub(crate) fn items(value: &Value) -> &[Value] {
    match value {
        Value::List(items) | Value::Tuple(items) => items,
        _ => &[],
    }
}

/// The floats of a validated `List[float]` (non-floats dropped).
pub(crate) fn floats(value: &Value) -> Vec<f64> {
    items(value).iter().filter_map(float_of).collect()
}

/// A field of a validated model, `None` for no model or no such field.
pub(crate) fn field<'a>(model: &'a Value, name: &str) -> Option<&'a Value> {
    match model {
        Value::Model(instance) => instance.get(name),
        _ => None,
    }
}

/// A field of a model that must be there.
pub(crate) fn required<'a>(model: &'a Value, name: &str) -> Result<&'a Value, Error> {
    field(model, name).ok_or_else(|| Error::Undefined(format!("no field {name} in the document")))
}

/// A float field.
pub(crate) fn float_field(model: &Value, name: &str) -> Result<f64, Error> {
    float_of(required(model, name)?)
        .ok_or_else(|| Error::Undefined(format!("field {name} is no float")))
}

/// An optional float field.
pub(crate) fn optional_float_field(model: &Value, name: &str) -> Result<Option<f64>, Error> {
    match required(model, name)? {
        Value::None => Ok(None),
        other => float_of(other)
            .map(Some)
            .ok_or_else(|| Error::Undefined(format!("field {name} is no float"))),
    }
}

/// A str field, or the value of a str enum member.
pub(crate) fn str_field(model: &Value, name: &str) -> Result<String, Error> {
    required(model, name)?
        .as_str_like()
        .map(str::to_owned)
        .ok_or_else(|| Error::Undefined(format!("field {name} is no str")))
}

/// A bool field.
pub(crate) fn bool_field(model: &Value, name: &str) -> Result<bool, Error> {
    match required(model, name)? {
        Value::Bool(flag) => Ok(*flag),
        _ => Err(Error::Undefined(format!("field {name} is no bool"))),
    }
}

/// An optional str field.
pub(crate) fn optional_str_field(model: &Value, name: &str) -> Result<Option<String>, Error> {
    match required(model, name)? {
        Value::None => Ok(None),
        _ => str_field(model, name).map(Some),
    }
}

/// A `List[float]` field.
pub(crate) fn floats_field(model: &Value, name: &str) -> Result<Vec<f64>, Error> {
    let value = required(model, name)?;
    let values = items(value);
    values
        .iter()
        .map(|item| {
            float_of(item).ok_or_else(|| Error::Undefined(format!("field {name} holds no float")))
        })
        .collect()
}
