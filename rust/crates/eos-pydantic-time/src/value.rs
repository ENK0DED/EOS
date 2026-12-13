//! Conversion of the values of `eos-pydantic` into the inputs of `eos-time`, and of the
//! errors of `eos-time` into what a validator function of pydantic raises.

use eos_pydantic::errors::ErrorKind;
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{EnumKind, Int, PyErrorValue, Value};
use eos_time::datetimeutil::Input;
use eos_time::error::PyError;
use eos_time::pyint::BigInt;

use crate::objects::{as_date, as_datetime, as_duration, as_time, as_zone};

/// The `eos-time` input of a value; `None` for a value `eos-time` has no form for (bytes,
/// sets, models and objects of other crates).
#[must_use]
pub fn to_input(value: &Value) -> Option<Input> {
    Some(match value {
        Value::None => Input::None,
        Value::Bool(b) => Input::Bool(*b),
        Value::Int(Int::Small(i)) => Input::Int(*i),
        Value::Int(Int::Big(big)) => {
            let text = big.magnitude().to_string();
            Input::BigInt(BigInt::from_ascii_digits(
                text.as_bytes(),
                big.sign() == num_bigint::Sign::Minus,
            ))
        }
        Value::Float(f) => Input::Float(*f),
        Value::Str(s) => Input::Str(s.clone()),
        Value::List(items) => Input::List(items.iter().map(to_input).collect::<Option<_>>()?),
        Value::Tuple(items) => Input::Tuple(items.iter().map(to_input).collect::<Option<_>>()?),
        Value::Dict(dict) => Input::Dict(
            dict.iter()
                .map(|(k, v)| Some((k.as_str_like()?.to_owned(), to_input(v)?)))
                .collect::<Option<_>>()?,
        ),
        // An enum member with `int` or `str` mixed in is an instance of `int` or `str`, and
        // `to_time` reads it as its value; a plain enum is neither.
        Value::Enum(member) => match member.class.kind {
            EnumKind::IntMixin | EnumKind::IntEnum | EnumKind::StrEnum | EnumKind::StrMixin => {
                to_input(member.value())?
            }
            EnumKind::Plain => return None,
        },
        Value::Ext(_) => {
            if let Some(dt) = as_datetime(value) {
                Input::DateTime(dt.clone())
            } else if let Some(date) = as_date(value) {
                Input::Date(*date)
            } else if let Some(time) = as_time(value) {
                Input::Time(time.clone())
            } else if let Some(duration) = as_duration(value) {
                Input::Duration(duration.clone())
            } else {
                Input::Zone(as_zone(value)?.clone())
            }
        }
        _ => return None,
    })
}

/// The exception object of an `eos-time` error, as it stands in a `ctx`.
#[must_use]
pub fn exception(error: &PyError) -> PyErrorValue {
    PyErrorValue {
        class: error.kind.name().to_owned(),
        message: error.message.clone(),
    }
}

/// What pydantic makes of an exception a validator function raises: a `value_error`
/// for a `ValueError` (of any subclass, which `ctx` names), else the exception goes
/// out of the validation.
#[must_use]
pub fn fn_error(error: &PyError) -> FnError {
    if error.is_value_error() {
        FnError::Known(Box::new(ErrorKind::new(
            "value_error",
            vec![("error", Value::Exception(exception(error)))],
        )))
    } else {
        FnError::Other(exception(error))
    }
}
