//! Reading the fields of validated model instances, in validator closures and in the
//! conversions of instances to the structs of this crate.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::errors::LocItem;
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{Config, Extra, Meta, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ExtObject, ExtValue, Int, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::DateTime;

use crate::error::{Error, Result};

/// A field of a model instance, `None` for another value or a missing field.
pub(crate) fn get<'a>(model: &'a Value, name: &str) -> Option<&'a Value> {
    match model {
        Value::Model(instance) => instance.get(name),
        _ => None,
    }
}

/// A float as Python compares it: a `float`, an `int` or a `bool`.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        Value::Int(Int::Small(int)) =>
        {
            #[allow(clippy::cast_precision_loss)]
            Some(*int as f64)
        }
        Value::Int(int) => int.to_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        _ => None,
    }
}

/// The error of a validator closure that meets a value its model cannot hold.
pub(crate) fn unexpected(name: &str) -> FnError {
    FnError::Value(format!("unexpected value of the field {name}"))
}

/// The float of the field `name` in a validator closure.
pub(crate) fn float_field(model: &Value, name: &str) -> std::result::Result<f64, FnError> {
    get(model, name)
        .and_then(number)
        .ok_or_else(|| unexpected(name))
}

/// The date-time of the field `name` in a validator closure.
pub(crate) fn datetime_field<'a>(
    model: &'a Value,
    name: &str,
) -> std::result::Result<&'a DateTime, FnError> {
    get(model, name)
        .and_then(as_datetime)
        .ok_or_else(|| unexpected(name))
}

/// The error of a conversion of an instance that does not hold a field as its model
/// declares it.
fn not_held(class: &str, name: &str) -> Error {
    Error::Type(format!("{class}.{name} is not a validated field"))
}

/// The float of a field of a validated instance.
pub(crate) fn float_of(model: &Value, class: &str, name: &str) -> Result<f64> {
    get(model, name)
        .and_then(number)
        .ok_or_else(|| not_held(class, name))
}

/// The optional float of a field of a validated instance.
pub(crate) fn optional_float_of(model: &Value, class: &str, name: &str) -> Result<Option<f64>> {
    match get(model, name) {
        Some(Value::None) => Ok(None),
        Some(value) => number(value).map(Some).ok_or_else(|| not_held(class, name)),
        None => Err(not_held(class, name)),
    }
}

/// The optional bool of a field of a validated instance.
pub(crate) fn optional_bool_of(model: &Value, class: &str, name: &str) -> Result<Option<bool>> {
    match get(model, name) {
        Some(Value::None) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        _ => Err(not_held(class, name)),
    }
}

/// The text of a field of a validated instance.
pub(crate) fn str_of(model: &Value, class: &str, name: &str) -> Result<String> {
    get(model, name)
        .and_then(Value::as_str_like)
        .map(str::to_owned)
        .ok_or_else(|| not_held(class, name))
}

/// The optional text of a field of a validated instance.
pub(crate) fn optional_str_of(model: &Value, class: &str, name: &str) -> Result<Option<String>> {
    match get(model, name) {
        Some(Value::None) => Ok(None),
        Some(value) => value
            .as_str_like()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| not_held(class, name)),
        None => Err(not_held(class, name)),
    }
}

/// The items of a tuple or list field of a validated instance.
pub(crate) fn items_of<'a>(model: &'a Value, class: &str, name: &str) -> Result<&'a [Value]> {
    match get(model, name) {
        Some(Value::Tuple(items) | Value::List(items)) => Ok(items),
        _ => Err(not_held(class, name)),
    }
}

/// The date-time of a field of a validated instance.
pub(crate) fn datetime_of(model: &Value, class: &str, name: &str) -> Result<DateTime> {
    get(model, name)
        .and_then(as_datetime)
        .cloned()
        .ok_or_else(|| not_held(class, name))
}

/// `ThermalModel.model_config` of `thermal/thermalmodels.py`: `extra="forbid"`,
/// `allow_inf_nan=False`, `frozen=True`.
pub(crate) fn thermal_config() -> Config {
    Config {
        extra: Extra::Forbid,
        allow_inf_nan: false,
        frozen: true,
        ..Config::default()
    }
}

/// `Annotated[float, Field(strict=True, allow_inf_nan=False, <bounds>)]`: the constraints in
/// the order pydantic collects them from `Field`.
pub(crate) fn strict_finite_float(gt: Option<i64>, ge: Option<i64>) -> Type {
    let mut metadata = vec![Meta::Strict(true)];
    if let Some(gt) = gt {
        metadata.push(Meta::Gt(Value::from(gt)));
    }
    if let Some(ge) = ge {
        metadata.push(Meta::Ge(Value::from(ge)));
    }
    metadata.push(Meta::General {
        pattern: None,
        strip_whitespace: None,
        allow_inf_nan: Some(false),
    });
    Type::annotated(Type::Float, metadata)
}

/// A dict with text keys, in the order given.
pub(crate) fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `Model(**fields)`: validation of keyword arguments, as the reference builds its results.
pub(crate) fn build(class: &Arc<ModelClass>, fields: Vec<(&str, Value)>) -> Result<Value> {
    model_validate(class, &str_dict(fields), None).map_err(Error::from_model)
}

/// A NumPy `float64` scalar (`np.float64(x)`), as a validation error shows the input of a
/// field that the reference computes with NumPy and passes to the model unconverted.
/// Validation itself sees a `float`: `np.float64` subclasses it, and the model stores a
/// plain `float`.
#[derive(Debug)]
struct NumpyFloat64(f64);

impl ExtObject for NumpyFloat64 {
    fn type_name(&self) -> &str {
        "float64"
    }

    fn repr(&self) -> String {
        format!("np.float64({})", Value::Float(self.0).repr())
    }

    fn str(&self) -> String {
        Value::Float(self.0).repr()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| other.0 == self.0)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        matches!(
            class,
            "float64" | "float" | "floating" | "number" | "generic"
        )
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn class_repr(&self) -> String {
        "<class 'numpy.float64'>".to_owned()
    }
}

/// `Model(**fields)` where the floats of the named fields (and of their items) are NumPy
/// scalars in the reference: a validation error shows such an input as `np.float64`.
pub(crate) fn build_with_numpy(
    class: &Arc<ModelClass>,
    fields: Vec<(&str, Value)>,
    numpy: &[&str],
) -> Result<Value> {
    match build(class, fields) {
        Err(Error::Validation(mut error)) => {
            for line in &mut error.errors {
                let numpy_field = matches!(
                    line.loc.first(),
                    Some(LocItem::Str(name)) if numpy.contains(&name.as_str())
                );
                if let (true, Value::Float(float)) = (numpy_field, &line.input) {
                    line.input = Value::Ext(ExtValue(Arc::new(NumpyFloat64(*float))));
                }
            }
            Err(Error::Validation(error))
        }
        other => other,
    }
}

/// An optional float as a value.
pub(crate) fn optional_float(value: Option<f64>) -> Value {
    value.map_or(Value::None, Value::Float)
}

/// A tuple of texts.
pub(crate) fn str_tuple<S: AsRef<str>>(items: &[S]) -> Value {
    Value::Tuple(
        items
            .iter()
            .map(|item| Value::from(item.as_ref()))
            .collect(),
    )
}
