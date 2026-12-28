//! `core/emsettings.py`: `EnergyManagementMode`, `ems_default_mode` and
//! `EnergyManagementCommonSettings`.

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{EnumClass, Value};
use eos_time::pystr;

use crate::configabc::{is_home_assistant_addon, settings_model, str_enum};
use crate::extra;

/// The module of the classes.
pub const MODULE: &str = "akkudoktoreos.core.emsettings";

/// `class EnergyManagementMode(StrEnum)`.
#[must_use]
pub fn energy_management_mode() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "EnergyManagementMode",
            &["DISABLED", "PREDICTION", "OPTIMIZATION"],
        )
    })
}

/// `ems_default_mode()`: `OPTIMIZATION` in a Home Assistant add-on, else `DISABLED`.
#[must_use]
pub fn ems_default_mode() -> Value {
    if is_home_assistant_addon() {
        energy_management_mode().member("OPTIMIZATION")
    } else {
        energy_management_mode().member("DISABLED")
    }
}

/// The values of the members of an enum class, in their order.
pub(crate) fn member_values(class: &Arc<EnumClass>) -> Vec<String> {
    class
        .members
        .iter()
        .map(|(_, value)| value.as_str_like().unwrap_or_default().to_owned())
        .collect()
}

/// `EnergyManagementCommonSettings._validate_notify_url` (after, `notify_url`).
fn validate_notify_url(value: &Value) -> Result<Value, FnError> {
    let Some(text) = value.as_str_like() else {
        // `None` (the only other value of `Optional[str]`).
        return Ok(Value::None);
    };
    if pystr::strip(text).is_empty() {
        return Ok(Value::None);
    }
    let text = pystr::strip(text);
    if !(text.starts_with("http://") || text.starts_with("https://")) {
        return Err(FnError::Value(
            "notify_url must be an http:// or https:// URL".to_owned(),
        ));
    }
    Ok(Value::from(text))
}

/// `class EnergyManagementCommonSettings(SettingsBaseModel)`.
///
/// The description of `mode` names the default mode of the environment when the class is
/// built first (in Python: when the module is imported).
#[must_use]
pub fn energy_management_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let modes = member_values(energy_management_mode());
        let default_mode = ems_default_mode();
        let default_mode = default_mode.as_str_like().unwrap_or_default().to_owned();
        settings_model(
            "EnergyManagementCommonSettings",
            MODULE,
            "Energy Management Configuration.",
        )
        .field(
            "startup_delay",
            Type::Float,
            Field::default(5).ge(1).json_schema_extra(extra(
                "Startup delay in seconds for EOS energy management runs.",
                None,
            )),
        )
        .field(
            "interval",
            Type::Float,
            Field::default(300.0).ge(60.0).json_schema_extra(extra(
                "Interval between EOS energy management runs [seconds]. With a heat pump \
                 'thermal.plan_ttl_seconds' must be longer.",
                Some(vec![Value::from("300")]),
            )),
        )
        .field(
            "mode",
            Type::Enum(Arc::clone(energy_management_mode())),
            Field::factory("ems_default_mode", ems_default_mode).json_schema_extra(extra(
                &format!(
                    "Energy management mode [{}]. Defaults to {default_mode}.",
                    modes.join(" | ")
                ),
                Some(vec![Value::from("OPTIMIZATION")]),
            )),
        )
        .field(
            "notify_url",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(extra(
                "URL that receives an HTTP POST with a small JSON event after every completed \
                 optimization, so a client can fetch the new solution right away instead of \
                 polling for it. None = off.",
                Some(vec![
                    Value::None,
                    Value::from("http://127.0.0.1:8080/api/eos/solution-ready"),
                ]),
            )),
        )
        .field_validator(
            &["notify_url"],
            "_validate_notify_url",
            FieldValidatorFn::After(Arc::new(|value, _| validate_notify_url(value))),
        )
        .computed_field(
            "modes",
            Type::list(Type::Str),
            Some("Available energy management modes."),
            |_| {
                Value::List(
                    member_values(energy_management_mode())
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                )
            },
        )
        .build()
    })
}
