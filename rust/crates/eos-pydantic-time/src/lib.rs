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
pub mod serialize;
pub mod speedate;
pub mod value;
pub mod zones;

use std::sync::Arc;

use eos_pydantic::schema::{ExtType, Meta, Type};
use eos_pydantic::validate::{CoreSchema, FnError, Info};
use eos_pydantic::value::{ModelInstance, Value};
use eos_time::datetime::TimeClass;
use eos_time::datetimeutil::{time_serialize, time_validate};
use eos_time::error::PyError;
use eos_time::tz;

use crate::objects::{as_datetime, as_time, from_datetime, from_time};

/// An annotation of this crate: its name and core schema.
struct Annotation {
    name: &'static str,
    schema: fn() -> CoreSchema,
}

impl ExtType for Annotation {
    fn name(&self) -> &str {
        self.name
    }

    fn core_schema(&self) -> CoreSchema {
        (self.schema)()
    }
}

fn annotation(name: &'static str, schema: fn() -> CoreSchema) -> Type {
    Type::Ext(Arc::new(Annotation { name, schema }))
}

/// `DateTime` of `utils/datetimeutil.py` (`pendulum_dt.DateTime`).
#[must_use]
pub fn pendulum_datetime() -> Type {
    annotation("DateTime", pendulum::datetime_schema)
}

/// `Duration` of `utils/datetimeutil.py` (`pendulum_dt.Duration`).
#[must_use]
pub fn pendulum_duration() -> Type {
    annotation("Duration", pendulum::duration_schema)
}

/// `Date` of `utils/datetimeutil.py` (`pendulum_dt.Date`).
#[must_use]
pub fn pendulum_date() -> Type {
    annotation("Date", pendulum::date_schema)
}

/// `datetime.datetime`.
#[must_use]
pub fn datetime() -> Type {
    annotation("datetime", || {
        CoreSchema::Custom(Arc::new(core::DateTimeValidator { aware: false }))
    })
}

/// `pydantic.AwareDatetime`.
#[must_use]
pub fn aware_datetime() -> Type {
    annotation("AwareDatetime", || {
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
    let message = || format!("{INVALID}{}", value.str());
    let converted = matches!(value, Value::Tuple(_)) || holds_member(value);
    let result = match input {
        Some(input) => time_validate(&input).map_err(|error| {
            if converted && error.message.starts_with(INVALID) {
                PyError {
                    message: message(),
                    ..error
                }
            } else {
                error
            }
        }),
        None => Err(PyError::value(message())),
    };
    result.map(from_time).map_err(|e| value::fn_error(&e))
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
/// `no_info_after_validator_function(Time._validate, any_schema())`.
///
/// Its serializer (`plain_serializer_function_ser_schema(Time._serialize)`, a `str` in
/// both modes) has no place in an annotation of `eos-pydantic`: a model with a field of
/// this type adds [`time_field_serializer`] for its fields.
#[must_use]
pub fn time() -> Type {
    annotation("Time", || CoreSchema::After {
        func: Arc::new(validate_time),
        name: "_validate".into(),
        inner: Box::new(CoreSchema::Any),
    })
}

/// The serializer `Time._serialize` of EOS's `Time` as a `@field_serializer` in mode
/// plain, for the fields of type [`time`] or `Optional` of it (`None` and other values pass
/// unchanged). A list of times passes unchanged too, so its items are dumped by inference
/// (speedate's text in JSON), where Python serializes each item with `Time._serialize`.
pub fn time_field_serializer() -> impl Fn(&ModelInstance, &Value) -> Value + Send + Sync + 'static {
    |_: &ModelInstance, value: &Value| match as_time(value) {
        Some(t) if t.class == TimeClass::Eos => {
            time_serialize(Some(t)).map_or_else(|_| value.clone(), Value::Str)
        }
        _ => value.clone(),
    }
}
