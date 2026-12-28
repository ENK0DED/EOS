//! `config/configabc.py:to_site_datetime` and `validating_with`: a date input of the settings
//! without timezone is local time at the configured location, not on the host.
//!
//! Python reads the location of a context variable, which `validating_with` sets to the
//! general settings that are validated together with the other ones, and outside of a
//! validation of the configuration the location of the configuration in use
//! (`SettingsBaseModel.config.general`). A validator here has no access to a configuration,
//! so the caller names the zone in both cases with [`validating_with`]; without it, the
//! timezone of the host applies, as in Python without any configuration.

use std::cell::RefCell;

use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_pydantic_time::value::{fn_error, to_input};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

use crate::common::value_error;

thread_local! {
    /// The zone of the settings validated on this thread, `None` without a configuration.
    static SITE_TIMEZONE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Puts the former zone back, also when the validation unwinds.
struct Restore(Option<String>);

impl Drop for Restore {
    fn drop(&mut self) {
        let former = self.0.take();
        SITE_TIMEZONE.with(|zone| *zone.borrow_mut() = former);
    }
}

/// `validating_with(general)`: runs `validate` and reads the times without timezone in it in
/// `timezone`, the `general.timezone` of the settings that are validated, or of the
/// configuration in use. `None` or an empty zone (a location without coordinates) means UTC.
pub fn validating_with<R>(timezone: Option<&str>, validate: impl FnOnce() -> R) -> R {
    let zone = timezone.filter(|zone| !zone.is_empty()).unwrap_or("UTC");
    let _restore = Restore(SITE_TIMEZONE.with(|site| site.replace(Some(zone.to_owned()))));
    validate()
}

/// `to_site_datetime(value)` in a validator that keeps `None`: the date input as moment, an
/// input without timezone (also a datetime object) as wall-clock time at the site.
///
/// # Errors
///
/// The exception of `to_datetime` for a value that is no date input.
pub fn to_site_datetime(value: &Value) -> Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(Value::None);
    }
    let mut input = to_input(value)
        .ok_or_else(|| value_error(format!("Unsupported date input type: {}", value.repr())))?;
    // `datetimeutil.py:to_wall_datetime`: written out, a datetime object is read like a text.
    if let Input::DateTime(moment) = &input
        && moment.tz.is_none()
    {
        input = Input::Str(moment.isoformat('T').map_err(|error| fn_error(&error))?);
    }
    let zone = match SITE_TIMEZONE.with(|site| site.borrow().clone()) {
        Some(zone) => Some(zone),
        None => eos_commonsettings::runtime::site_timezone().map_err(FnError::Other)?,
    }
    .map_or(Input::None, Input::Str);
    match to_datetime(&input, &Input::None, &zone, false, false)
        .map_err(|error| fn_error(&error))?
    {
        Formatted::Value(moment) => Ok(eos_pydantic_time::objects::from_datetime(moment)),
        Formatted::Text(text) => Ok(Value::Str(text)),
    }
}
