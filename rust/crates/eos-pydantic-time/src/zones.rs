//! Zone names held in plain `str` fields and checked by field validators:
//! `GeneralSettings.validate_timezone_override` (`config/config.py`) and
//! `PydanticDateTimeDataFrame.validate_timezone` / `PydanticDateTimeSeries.
//! validate_timezone` (`core/pydantic.py`).

use std::sync::Arc;

use eos_pydantic::schema::FieldValidatorFn;
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::Value;
use eos_time::datetimeutil::canonicalize_tz_name;
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::tz::{self, ZoneClass};

use crate::value::fn_error;

/// `GeneralSettings.validate_timezone_override(value)`: `pendulum.timezone(value).name`,
/// with the aliases of UTC as `UTC`.
///
/// # Errors
///
/// `ValueError("Unknown timezone '<value>'.")` for any exception of the lookup.
pub fn validate_timezone_override(value: Option<&str>) -> PyResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let name = tz::timezone(value)
        .ok()
        .and_then(|zone| zone.pendulum_name())
        .ok_or_else(|| PyError::value(format!("Unknown timezone '{value}'.")))?;
    Ok(Some(canonicalize_tz_name(&name)))
}

/// `PydanticDateTimeDataFrame.validate_timezone(v)` (and that of
/// `PydanticDateTimeSeries`): `ZoneInfo(v)` must find the zone.
///
/// # Errors
///
/// `ValueError("Invalid timezone: <v>")` for a `KeyError` (a zone that does not exist);
/// the other errors of `ZoneInfo` (a key that is no normalized relative path) as they are.
pub fn validate_zoneinfo_key(value: Option<&str>) -> PyResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match tz::zone(value, ZoneClass::Stdlib) {
        Ok(_) => Ok(Some(value.to_owned())),
        Err(e) if matches!(e.kind, Kind::KeyError | Kind::ZoneInfoNotFoundError) => {
            Err(PyError::value(format!("Invalid timezone: {value}")))
        }
        Err(e) => Err(e),
    }
}

/// A field validator in mode after of one of the functions above.
fn field_validator(func: fn(Option<&str>) -> PyResult<Option<String>>) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(
        move |value: &Value, _: &Info| -> Result<Value, FnError> {
            let text = match value {
                Value::None => None,
                other => match other.as_str_like() {
                    Some(text) => Some(text),
                    None => return Ok(value.clone()),
                },
            };
            func(text)
                .map(|name| name.map_or(Value::None, Value::Str))
                .map_err(|e| fn_error(&e))
        },
    ))
}

/// `validate_timezone_override` as the field validator of `GeneralSettings`.
#[must_use]
pub fn timezone_override_validator() -> FieldValidatorFn {
    field_validator(validate_timezone_override)
}

/// `validate_timezone` as the field validator of `PydanticDateTimeDataFrame` and
/// `PydanticDateTimeSeries`.
#[must_use]
pub fn zoneinfo_key_validator() -> FieldValidatorFn {
    field_validator(validate_zoneinfo_key)
}
