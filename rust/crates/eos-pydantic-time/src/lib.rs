//! The date, time, duration and zone field types of the models of EOS, on top of
//! `eos-pydantic` (pydantic 2.14.4, pydantic-core 2.50.5) and `eos-time`.
//!
//! Each function returns the [`Type`] of one annotation that a model in
//! `src/akkudoktoreos` uses, with pydantic's validation, errors and dumps:
//!
//! - [`pendulum_datetime`], [`pendulum_duration`], [`pendulum_date`]: `DateTime`,
//!   `Duration` and `Date` of `utils/datetimeutil.py` (`pydantic_extra_types.pendulum_dt`
//!   2.11.2);
//! - [`time`]: EOS's own `Time` of `utils/datetimeutil.py`;
//! - [`datetime`] and [`aware_datetime`]: `datetime.datetime` and `pydantic.AwareDatetime`
//!   (pydantic-core with speedate 0.18.0, [`speedate`]);
//! - [`utc_datetime`]: `UTCDatetime` of `thermal/thermalmodels.py`;
//! - [`zones`]: the field validators of zone names held in `str` fields.
//!
//! Values are [`eos_pydantic::value::Value::Ext`] objects of [`objects`].

pub mod core;
pub mod objects;
pub mod pendulum;
pub mod speedate;
pub mod value;
pub mod zones;

use std::sync::Arc;

use eos_pydantic::schema::{ExtSerializer, ExtType, Meta, SerMode, Type};
use eos_pydantic::validate::{CoreSchema, FnError, Info};
use eos_pydantic::value::{PyErrorValue, Value};
use eos_time::datetime::{DateTime, DtClass};
use eos_time::datetimeutil::{time_serialize, time_validate};
use eos_time::duration::DurClass;
use eos_time::error::{PyError, PyResult};
use eos_time::formatter::{self, Target};
use eos_time::pyre;
use eos_time::tz;

use crate::objects::{
    as_datetime, as_duration, as_time, from_datetime, from_time, to_iso8601_string,
};
use crate::value::exception;

/// The serializer of an annotation: its `__name__` and function.
type SerializerFn = fn(&Value, SerMode) -> Result<Value, PyErrorValue>;

/// An annotation of this crate: the `__module__` and `__qualname__` of its class, its core
/// schema and serializer.
struct Annotation {
    module: &'static str,
    name: &'static str,
    schema: fn() -> CoreSchema,
    serializer: Option<(&'static str, SerializerFn)>,
}

impl ExtType for Annotation {
    fn name(&self) -> &str {
        self.name
    }

    /// `repr(cls)`: `<class 'module.qualname'>` (`pydantic/time/annotation_class_repr`).
    fn class_repr(&self) -> String {
        format!("<class '{}.{}'>", self.module, self.name)
    }

    fn core_schema(&self) -> CoreSchema {
        (self.schema)()
    }

    fn serializer(&self) -> Option<ExtSerializer> {
        self.serializer
            .map(|(name, func)| ExtSerializer::new(name, func))
    }
}

/// The module of the classes of `pydantic_extra_types.pendulum_dt`, which
/// `utils/datetimeutil.py` exports as its own `DateTime`, `Duration` and `Date`.
const PENDULUM_DT: &str = "pydantic_extra_types.pendulum_dt";

fn annotation(module: &'static str, name: &'static str, schema: fn() -> CoreSchema) -> Type {
    Type::Ext(Arc::new(Annotation {
        module,
        name,
        schema,
        serializer: None,
    }))
}

/// `AttributeError: '<type>' object has no attribute '<name>'` of a value of the wrong
/// type in a slot of an annotation (`model_construct`): `<type>` is the `tp_name` of its
/// class.
fn no_attribute(value: &Value, name: &str) -> PyErrorValue {
    let owner = match value {
        Value::Ext(ext) => objects::tp_name(ext.0.as_ref()),
        other => other.type_name(),
    };
    PyErrorValue {
        class: "AttributeError".into(),
        message: format!("'{owner}' object has no attribute '{name}'"),
    }
}

/// `DateTime` of `utils/datetimeutil.py` (`pendulum_dt.DateTime`).
#[must_use]
pub fn pendulum_datetime() -> Type {
    annotation(PENDULUM_DT, "DateTime", pendulum::datetime_schema)
}

/// `Duration` of `utils/datetimeutil.py` (`pendulum_dt.Duration`), with its serializer
/// `plain_serializer_function_ser_schema(lambda instance: instance.to_iso8601_string(),
/// when_used='json-unless-none')`.
#[must_use]
pub fn pendulum_duration() -> Type {
    Type::Ext(Arc::new(Annotation {
        module: PENDULUM_DT,
        name: "Duration",
        schema: pendulum::duration_schema,
        serializer: Some(("<lambda>", serialize_duration)),
    }))
}

/// The serializer of `pendulum_dt.Duration`: in mode json and for a value other than
/// `None`, `instance.to_iso8601_string()`, a method of `pendulum_dt.Duration` and of
/// pendulum's `DateTime` (which `model_construct` may put there); otherwise the value is
/// dumped by inference.
fn serialize_duration(value: &Value, mode: SerMode) -> Result<Value, PyErrorValue> {
    if mode == SerMode::Python || matches!(value, Value::None) {
        return Ok(value.clone());
    }
    if let Some(d) = as_duration(value)
        && d.class == DurClass::Pydantic
    {
        return Ok(Value::Str(to_iso8601_string(d)));
    }
    if let Some(dt) = as_datetime(value)
        && dt.class != DtClass::Stdlib
    {
        return dt
            .to_iso8601_string()
            .map(Value::Str)
            .map_err(|e| exception(&e));
    }
    Err(no_attribute(value, "to_iso8601_string"))
}

/// `Date` of `utils/datetimeutil.py` (`pendulum_dt.Date`).
#[must_use]
pub fn pendulum_date() -> Type {
    annotation(PENDULUM_DT, "Date", pendulum::date_schema)
}

/// `datetime.datetime`.
#[must_use]
pub fn datetime() -> Type {
    annotation("datetime", "datetime", || {
        CoreSchema::Custom(Arc::new(core::DateTimeValidator { aware: false }))
    })
}

/// `pydantic.AwareDatetime`.
#[must_use]
pub fn aware_datetime() -> Type {
    annotation("pydantic.types", "AwareDatetime", || {
        CoreSchema::Custom(Arc::new(core::DateTimeValidator { aware: true }))
    })
}

/// `UTCDatetime = Annotated[AwareDatetime, AfterValidator(_as_utc)]` of
/// `thermal/thermalmodels.py`: `_as_utc(v)` is `UTC.convert(v)`.
#[must_use]
pub fn utc_datetime() -> Type {
    let as_utc = Arc::new(|value: &Value, _: &Info| -> Result<Value, FnError> {
        let Some(dt) = as_datetime(value) else {
            return Ok(value.clone());
        };
        eos_time::datetime::convert(&tz::utc(), dt, false)
            .map(from_datetime)
            .map_err(|e| value::fn_error(&e))
    });
    Type::annotated(
        aware_datetime(),
        vec![Meta::After(as_utc, "_as_utc".into())],
    )
}

/// `Time._validate` of `utils/datetimeutil.py`.
///
/// `to_time` reads only the first four items of a tuple (`padded[:4]`), so only those are
/// converted, and an enum member with `int` or `str` mixed in as its value
/// ([`value::to_input`]). Its error, `ValueError(f"Invalid time value: {value}")`, names
/// the value as it came: the whole tuple, a member as `str(member)`, a member inside a
/// container as its `repr` (`[<Hour.NOON: 12>]`). `None` keeps its own message (`Time
/// value cannot be None`). A value `eos-time` has no form for fails with that error.
fn validate_time(value: &Value, _: &Info) -> Result<Value, FnError> {
    const INVALID: &str = "Invalid time value: ";
    let input = match value {
        Value::Tuple(items) if items.len() > 4 => {
            value::to_input(&Value::Tuple(items.iter().take(4).cloned().collect()))
        }
        other => value::to_input(other),
    };
    // The f-string calls `str(value)`, whose error leaves the validator instead.
    let message = || value.try_str().map(|text| format!("{INVALID}{text}"));
    let converted = matches!(value, Value::Tuple(_)) || holds_member(value);
    let result = match input {
        Some(input) => match time_validate(&input) {
            Err(error) if converted && error.message.starts_with(INVALID) => match message() {
                Ok(message) => Err(PyError { message, ..error }),
                Err(raised) => return Err(raised_in_validator(raised)),
            },
            other => other,
        },
        None => match message() {
            Ok(message) => Err(PyError::value(message)),
            Err(raised) => return Err(raised_in_validator(raised)),
        },
    };
    result.map(from_time).map_err(|e| value::fn_error(&e))
}

/// An exception that leaves a validator function: a `ValueError` is a `value_error`, an
/// `AssertionError` an `assertion_error`, any other goes out of the validation.
fn raised_in_validator(error: PyErrorValue) -> FnError {
    match error.class.as_str() {
        "ValueError" => FnError::Known(Box::new(eos_pydantic::errors::ErrorKind::new(
            "value_error",
            vec![("error", Value::Exception(error))],
        ))),
        "AssertionError" => FnError::Assertion(error.message),
        _ => FnError::Other(error),
    }
}

/// Whether `value` is or holds an enum member, which [`value::to_input`] converts to its
/// value: the input of `eos-time` then spells it differently.
fn holds_member(value: &Value) -> bool {
    match value {
        Value::Enum(_) => true,
        Value::List(items) | Value::Tuple(items) => items.iter().any(holds_member),
        Value::Dict(dict) => dict
            .iter()
            .any(|(key, item)| holds_member(key) || holds_member(item)),
        _ => false,
    }
}

/// `Time` of `utils/datetimeutil.py`:
/// `no_info_after_validator_function(Time._validate, any_schema(),
/// serialization=plain_serializer_function_ser_schema(Time._serialize,
/// return_schema=str_schema()))`, whose serializer gives text in both modes.
#[must_use]
pub fn time() -> Type {
    Type::Ext(Arc::new(Annotation {
        module: "akkudoktoreos.utils.datetimeutil",
        name: "Time",
        schema: || CoreSchema::After {
            func: Arc::new(validate_time),
            name: "_validate".into(),
            inner: Box::new(CoreSchema::Any),
        },
        serializer: Some(("_serialize", serialize_time)),
    }))
}

/// `Time._serialize(value)`: `""` for `None`, else the text of `value.format(...)` and
/// its zone. It reads `value.tzinfo` first and then calls `value.format`, so a value
/// without `tzinfo` raises on that, one of the standard library on `format`; a pendulum
/// `DateTime` has both and writes its time of day.
fn serialize_time(value: &Value, _: SerMode) -> Result<Value, PyErrorValue> {
    if matches!(value, Value::None) {
        return Ok(Value::Str(String::new()));
    }
    let text = if let Some(t) = as_time(value) {
        time_serialize(Some(t))
    } else if let Some(dt) = as_datetime(value) {
        datetime_as_time_text(dt)
    } else {
        return Err(no_attribute(value, "tzinfo"));
    };
    text.map(Value::Str).map_err(|e| exception(&e))
}

/// `Time._serialize` of a date-time (`eos_time::datetimeutil::time_serialize` for a
/// time). Only `model_construct` puts a date-time in a slot of `Time`, so the pattern is
/// compiled for each call.
fn datetime_as_time_text(dt: &DateTime) -> PyResult<String> {
    if dt.class == DtClass::Stdlib {
        return Err(PyError::new(
            eos_time::error::Kind::AttributeError,
            "'datetime.datetime' object has no attribute 'format'",
        ));
    }
    let format = |fmt: &str| formatter::format(Target::DateTime(dt), fmt);
    let Some(tz) = &dt.tz else {
        return format("HH:mm:ss.SSSSSS");
    };
    let tz_str = tz.str()?;
    if tz_str == "UTC" || tz_str == "Etc/UTC" {
        return Ok(format!("{} UTC", format("HH:mm:ss.SSSSSS")?));
    }
    if pyre::match_start(r"[+-]\d{2}:?\d{2}", false, false)?.is_match(&tz_str) {
        return format("HH:mm:ss.SSSSSSZZ");
    }
    Ok(format!("{} {tz_str}", format("HH:mm:ss.SSSSSS")?))
}
