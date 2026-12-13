//! `BaseInstruction` of `core/emplan.py`: the fields, the `accept_resource_id` validator
//! and the computed `resource_id` every instruction class has, the abstract class itself,
//! and `duration()` of the instruction classes.
//!
//! `eos-pydantic` has no class inheritance: an instruction class starts from
//! [`instruction_model`], which declares what `BaseInstruction` declares, in its order,
//! before the class adds its own fields (pydantic puts the fields of a base class first).

use std::sync::Arc;

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pydantic::{getattr, pydantic_base_model};
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::{Dict, EnumKind, ModelInstance, PyErrorValue, Value, py_eq};
use eos_pydantic_time::objects;
use eos_time::duration::{DurClass, Duration};
use eos_time::timedelta::Num;

use super::{date_time, described, ids, none, pebc, pystr, required};

/// The docstring of the property `resource_id`, which pydantic takes as the description of
/// the computed field.
const RESOURCE_ID_DOC: &str = "Get the resource identifier component from the instruction's `id`.

Assumes the `id` follows the format `{resource_id}@{UUID}`. Extracts the resource_id part
of the id by splitting at the last @.

Returns:
    str: The resource identifier prefix of `id`, or an empty string if `id` is None.";

/// A class that derives from `BaseInstruction`: its fields `id`, `execution_time` and
/// `abnormal_condition`, the before validator `accept_resource_id` and the computed field
/// `resource_id`.
#[must_use]
pub fn instruction_model(name: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .field(
            "id",
            Type::optional(Type::Str),
            none(
                "Unique identifier of the instruction in the ResourceManager scope. If not provided and a `resource_id` is passed at instantiation, this will be auto-generated as `{resource_id}@{UUID}`.",
            ),
        )
        .field(
            "execution_time",
            date_time(),
            required("Start time of the instruction execution."),
        )
        .field(
            "abnormal_condition",
            Type::Bool,
            described(
                Field::default(Value::Bool(false)),
                "Indicates if this is an instruction for abnormal conditions. Defaults to False.",
            ),
        )
        .model_validator(
            "accept_resource_id",
            ModelValidatorFn::Before(Arc::new(accept_resource_id)),
        )
        .computed_field(
            "resource_id",
            Type::Str,
            Some(RESOURCE_ID_DOC),
            resource_id,
        )
}

/// `core/emplan.py:BaseInstruction`: the abstract base class of the instructions. Python
/// cannot make an instance of it: see [`instantiate`], [`construct`] and
/// [`refuse_abstract`].
#[must_use]
pub fn base_instruction() -> &'static Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| super::register(instruction_model("BaseInstruction"), Vec::new()))
}

/// The `TypeError` of `ABC` for an instance of `BaseInstruction`.
const ABSTRACT: &str = "Can't instantiate abstract class BaseInstruction without an implementation for abstract method 'duration'";

/// The `TypeError` of `ABC` for `BaseInstruction`, which `object.__new__` raises.
fn abstract_error() -> ModelError {
    ModelError::Raised(PyErrorValue {
        class: "TypeError".to_owned(),
        message: ABSTRACT.to_owned(),
    })
}

/// `cls(**kwargs)` of a model class, with the items of the dict `kwargs`: Python makes the
/// instance (`object.__new__`) before `__init__` validates, so for `BaseInstruction` the
/// `TypeError` of `ABC` comes first, whatever `kwargs` holds, and no validator runs (no
/// UUID is asked for). Other classes validate `kwargs` as `model_validate` does.
///
/// # Errors
///
/// `TypeError` for `BaseInstruction`; the `ValidationError` or the error a validator raises.
pub fn instantiate(class: &Arc<ModelClass>, kwargs: &Value) -> Result<Value, ModelError> {
    if Arc::ptr_eq(class, base_instruction()) {
        return Err(abstract_error());
    }
    eos_pydantic::model::model_validate(class, kwargs, None)
}

/// `cls.model_construct(**values)` of a model class: it makes the instance with
/// `cls.__new__` first, so for `BaseInstruction` the `TypeError` of `ABC`.
///
/// # Errors
///
/// `TypeError` for `BaseInstruction`.
pub fn construct(
    class: &Arc<ModelClass>,
    values: Vec<(String, Value)>,
) -> Result<Value, ModelError> {
    if Arc::ptr_eq(class, base_instruction()) {
        return Err(abstract_error());
    }
    Ok(eos_pydantic::model::model_construct(class, values))
}

/// What `BaseInstruction.model_validate(...)` and `model_validate_json` give: the
/// `TypeError` of the abstract class where the validation made an instance of it.
/// pydantic-core makes the instance only after the input is valid, so a `ValidationError`
/// and the errors of the validators come first. The class called and `model_construct`
/// make the instance first: [`instantiate`], [`construct`].
///
/// # Errors
///
/// `TypeError` for an instance of `BaseInstruction`; `result`'s own error.
pub fn refuse_abstract(result: Result<Value, ModelError>) -> Result<Value, ModelError> {
    match result {
        Ok(Value::Model(instance)) if Arc::ptr_eq(&instance.class, base_instruction()) => {
            Err(abstract_error())
        }
        other => other,
    }
}

/// `bool(value)` of Python for the values a validator meets.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(int) => !int.is_zero(),
        Value::Float(float) => *float != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::Bytes(bytes) => !bytes.is_empty(),
        Value::List(items) | Value::Tuple(items) => !items.is_empty(),
        Value::Set(items) | Value::FrozenSet(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        // A member of a `str` or `int` enum is a `str` or an `int`; other members are true.
        Value::Enum(member) => match member.class.kind {
            EnumKind::StrEnum | EnumKind::StrMixin | EnumKind::IntMixin => truthy(member.value()),
            EnumKind::Plain => true,
        },
        // `timedelta.__bool__`; the other objects of `eos-pydantic-time` are true.
        Value::Ext(_) => objects::as_duration(value).is_none_or(|d| d.td.is_nonzero()),
        Value::Model(_) | Value::Exception(_) => true,
    }
}

/// `values.pop("resource_id", None)` on what `accept_resource_id` received: Python calls
/// `pop` with two arguments on whatever the input is.
fn pop_error(input: &Value) -> FnError {
    let (class, message) = match input {
        Value::List(_) => (
            "TypeError",
            "pop expected at most 1 argument, got 2".to_owned(),
        ),
        Value::Set(_) => (
            "TypeError",
            "set.pop() takes no arguments (2 given)".to_owned(),
        ),
        other => (
            "AttributeError",
            format!(
                "'{}' object has no attribute 'pop'",
                super::py_type_name(other)
            ),
        ),
    };
    FnError::Other(PyErrorValue {
        class: class.to_owned(),
        message,
    })
}

/// `BaseInstruction.accept_resource_id`: takes `resource_id` out of the input and, where
/// it is true and `id` is not, sets `id` to `f"{resource_id}@{uuid.uuid4()}"`. The
/// f-string formats `resource_id` before `uuid4()` is called: a `ValueError` of
/// [`pystr::python_str`] becomes a `value_error` without asking for a UUID, its
/// `RecursionError` propagates.
///
/// Python changes the dict of the caller in place (`model_validate(data)` leaves `data`
/// without `resource_id`); the port validates a copy and leaves the input as it was. The
/// copy leaves `resource_id` out and only borrows it, so its depth does not matter here.
fn accept_resource_id(input: &Value, _info: &Info) -> Result<Value, FnError> {
    let Value::Dict(dict) = input else {
        return Err(pop_error(input));
    };
    let key = Value::from("resource_id");
    let (mut values, resource_id) = without_key(dict, &key);
    let resource_id = resource_id.unwrap_or(&Value::None);
    if truthy(resource_id) && !values.get_str("id").is_some_and(truthy) {
        let text = pystr::python_str(resource_id, pystr::Limits::default()).map_err(|error| {
            if error.class == "ValueError" {
                FnError::Value(error.message)
            } else {
                FnError::Other(PyErrorValue {
                    class: error.class.to_owned(),
                    message: error.message,
                })
            }
        })?;
        let id = format!("{text}@{}", ids::uuid4());
        values.insert(Value::from("id"), Value::from(id));
    }
    Ok(Value::Dict(values))
}

/// A copy of `dict` without `key`, and the value of `key`, which is borrowed: a value that
/// holds other values is not cloned.
fn without_key<'a>(dict: &'a Dict, key: &Value) -> (Dict, Option<&'a Value>) {
    let found = dict.get(key);
    match found {
        Some(
            Value::List(_)
            | Value::Tuple(_)
            | Value::Dict(_)
            | Value::Set(_)
            | Value::FrozenSet(_)
            | Value::Model(_),
        ) => {
            let mut copy = Dict::new();
            for (existing, value) in dict.iter() {
                if !py_eq(existing, key) {
                    copy.insert(existing.clone(), value.clone());
                }
            }
            (copy, found)
        }
        _ => {
            let mut copy = dict.clone();
            copy.remove(key);
            (copy, found)
        }
    }
}

/// The computed field `resource_id` of an instance whose `id` is a str or `None`, as
/// validation leaves it: `self.id.rsplit("@", 1)[0] if self.id else ""`. See
/// [`resource_id_of`] for any instance.
//
// WAITING: eos-pydantic: a computed field that can raise (for `model_dump` of an instance
// that `model_construct` filled); `repr` and `str` of an instance in this crate, and the
// plan methods, use `resource_id_of`.
fn resource_id(instance: &ModelInstance) -> Value {
    resource_id_of(instance).unwrap_or_else(|_| Value::from(""))
}

/// Whether the instance is of an instruction class (a class with the computed field
/// `resource_id` of `BaseInstruction`).
pub(crate) fn is_instruction(instance: &ModelInstance) -> bool {
    matches!(
        instance.class.name.as_str(),
        "BaseInstruction"
            | "PEBCInstruction"
            | "PPBCScheduleInstruction"
            | "PPBCStartInterruptionInstruction"
            | "PPBCEndInterruptionInstruction"
            | "OMBCInstruction"
            | "FRBCInstruction"
            | "DDBCInstruction"
    )
}

/// `instruction.resource_id` of any instance of an instruction class, also one that
/// `model_construct` filled: `self.id.rsplit("@", 1)[0] if self.id else ""`.
///
/// # Errors
///
/// For a true `id` that is no str: `TypeError` of `bytes.rsplit` for bytes, else the
/// `AttributeError` of a value without `rsplit`; the `AttributeError` of an instance
/// without `id`.
pub(crate) fn resource_id_of(instance: &ModelInstance) -> PyResult<Value> {
    let id = getattr(instance, "id")?;
    if !truthy(&id) {
        return Ok(Value::from(""));
    }
    // A member of a str enum is a str.
    if let Some(text) = id.as_str_like() {
        return Ok(Value::from(
            text.rsplit_once('@').map_or(text, |(head, _)| head),
        ));
    }
    Err(match id {
        Value::Bytes(_) => PyError::type_error("a bytes-like object is required, not 'str'"),
        other => PyError::attribute(format!(
            "'{}' object has no attribute 'rsplit'",
            super::py_type_name(&other)
        )),
    })
}

/// `instruction.duration()`: the time the instruction is active, `None` for an
/// instruction that is active until the next one. Only `PEBCInstruction` has one, the
/// longest of its power envelopes.
///
/// # Errors
///
/// `NotImplementedError` of `BaseInstruction.duration` for an instance of the abstract
/// class (only `model_construct` of the port can make one), `AttributeError` for a value
/// that is no instruction, and the `OverflowError` of a sum beyond `timedelta`.
pub fn duration(instruction: &Value) -> PyResult<Option<Value>> {
    let Value::Model(instance) = instruction else {
        return Err(no_duration(instruction));
    };
    match instance.class.name.as_str() {
        "PEBCInstruction" => pebc::instruction_duration(instance),
        "PPBCScheduleInstruction"
        | "PPBCStartInterruptionInstruction"
        | "PPBCEndInterruptionInstruction"
        | "OMBCInstruction"
        | "FRBCInstruction"
        | "DDBCInstruction" => Ok(None),
        "BaseInstruction" => Err(PyError::new(
            "NotImplementedError",
            "BaseInstruction must implement the `duration()` method.",
        )),
        _ => Err(no_duration(instruction)),
    }
}

fn no_duration(value: &Value) -> PyError {
    PyError::attribute(format!(
        "'{}' object has no attribute 'duration'",
        super::py_type_name(value)
    ))
}

/// `Duration(seconds=0)` of `pydantic_extra_types.pendulum_dt`.
pub(crate) fn zero_duration() -> PyResult<Duration> {
    let zero = Num::Int(0);
    Ok(Duration::new(
        zero,
        zero,
        zero,
        zero,
        zero,
        zero,
        zero,
        0,
        0,
        DurClass::Pydantic,
    )?)
}

/// `a + b` of two pendulum durations (`Duration.__add__` of pendulum 3.3):
/// `self.__class__(seconds=self.total_seconds() + other.total_seconds())`, so the sum
/// has the class of `a` and no years or months.
//
// WAITING: eos-time: `Duration + Duration` (`Duration.__add__`).
pub(crate) fn add_durations(a: &Duration, b: &Duration) -> PyResult<Duration> {
    let zero = Num::Int(0);
    Ok(Duration::new(
        zero,
        Num::Float(a.total_seconds() + b.total_seconds()),
        zero,
        zero,
        zero,
        zero,
        zero,
        0,
        0,
        a.class,
    )?)
}
