//! `config/configabc.py` without the time windows: `ConfigSaveMode`,
//! `is_home_assistant_addon`, `runtime_environment`, `OHMRAKEL42_ALGORITHM_NAME`,
//! `ConfigScope` and `SettingsBaseModel`.
//!
//! The time window models of the file (`TimeWindow`, `TimeWindowSequence`,
//! `ValueTimeWindow`, `ValueTimeWindowSequence`, `CycleTimeWindowSequence`) are another
//! package: their logic is in `eos-timewindow`, their models wait for the date types.
//! DATE FIELDS WAITING (the models as the reference declares them, lines 83–1280):
//! - `TimeWindow(SettingsBaseModel)`: `start_time: Time = ...` (required), `duration:
//!   Duration = Duration(0)`, `end_time: Optional[Time] = None`, `day_of_week:
//!   Optional[Union[int, str]] = None`, `date: Optional[Date] = None`, `month:
//!   Optional[int] = None`, `locale: Optional[str] = None`; validators
//!   `require_naive_time` (after, `start_time`, `end_time`), `transform_to_duration`
//!   (before, `duration`), the model validator `validate_day_of_week_with_locale` (after)
//!   and the field serializer `serialize_duration` (`duration`, `-> str`).
//! - `TimeWindowSequence(SettingsBaseModel, Generic[TimeWindowT])`, `TimeWindowT` bound to
//!   `TimeWindow`: `windows: list[TimeWindowT]` (factory `list`).
//! - `ValueTimeWindow(TimeWindow)`: `value: Optional[float] = None` with `ge=0`.
//! - `ValueTimeWindowSequence(TimeWindowSequence[ValueTimeWindow])`: `windows:
//!   list[ValueTimeWindow]` (factory `list`).
//! - `CycleTimeWindowSequence(ValueTimeWindowSequence)`: no fields of its own.

use std::sync::{Arc, OnceLock};

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{ModelBuilder, ModelClass};
use eos_pydantic::value::{EnumClass, EnumKind, Value};

use crate::runtime;

/// `class ConfigSaveMode(StrEnum)`: the save mode of the configuration file.
#[must_use]
pub fn config_save_mode() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| str_enum("ConfigSaveMode", &["AUTOMATIC", "MANUAL"]))
}

/// A `StrEnum` whose members' values are their names.
pub(crate) fn str_enum(name: &str, members: &[&str]) -> Arc<EnumClass> {
    EnumClass::new(
        name,
        EnumKind::StrEnum,
        members.iter().map(|m| (*m, Value::from(*m))).collect(),
    )
}

/// `is_home_assistant_addon()`: `"HASSIO_TOKEN" in os.environ or "SUPERVISOR_TOKEN" in
/// os.environ`, of the environment of the current [`runtime::Runtime`].
#[must_use]
pub fn is_home_assistant_addon() -> bool {
    let environment = &runtime::current().environment;
    environment.contains("HASSIO_TOKEN") || environment.contains("SUPERVISOR_TOKEN")
}

/// The Python version the reference reports (`sys.version.split()[0]`).
pub const REFERENCE_PYTHON_VERSION: &str = "3.13.13";

/// `os.getenv(name, "unknown")` as a `str`.
fn getenv_or_unknown(name: &str) -> PyResult<String> {
    match runtime::current().environment.get(name) {
        None => Ok("unknown".to_owned()),
        Some(value) => value.into_string().map_err(|_| {
            // Python decodes the bytes with `surrogateescape`: a str a Rust `String`
            // cannot hold.
            PyError::unported(format!("the value of {name} is not UTF-8"))
        }),
    }
}

/// `runtime_environment()`: a description of the runtime environment. `python_version`
/// stands for `sys.version.split()[0]` ([`REFERENCE_PYTHON_VERSION`] for the reference).
///
/// # Errors
///
/// The typed `Unported` error for a value of `HOMEASSISTANT_VERSION` that is not UTF-8,
/// which Python keeps with lone surrogates.
pub fn runtime_environment(python_version: &str) -> PyResult<String> {
    if is_home_assistant_addon() {
        let ha_version = getenv_or_unknown("HOMEASSISTANT_VERSION")?;
        return Ok(format!(
            "Home Assistant add-on (HA {ha_version}, Python {python_version})"
        ));
    }
    if runtime::current()
        .environment
        .contains("HOMEASSISTANT_CONFIG")
    {
        let ha_version = getenv_or_unknown("HOMEASSISTANT_VERSION")?;
        return Ok(format!(
            "Home Assistant Core (HA {ha_version}, Python {python_version})"
        ));
    }
    if runtime::current().files.exists("/.dockerenv") {
        return Ok(format!("Docker container (Python {python_version})"));
    }
    Ok(format!("Standalone Python (Python {python_version})"))
}

/// `OHMRAKEL42_ALGORITHM_NAME`.
pub const OHMRAKEL42_ALGORITHM_NAME: &str = "OHMRAKEL42";

/// `class ConfigScope(StrEnum)`: the scope of the `x-scope` entry of `json_schema_extra`.
#[must_use]
pub fn config_scope() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "ConfigScope",
            &["GENERAL", OHMRAKEL42_ALGORITHM_NAME, "UNUSED"],
        )
    })
}

/// The module of `SettingsBaseModel`.
pub const MODULE: &str = "akkudoktoreos.config.configabc";

/// `class SettingsBaseModel(PydanticBaseModel)` with its class variable `config` (see
/// [`runtime::Runtime::config`]).
// WAITING (eos-pydantic): the class declares no `ClassVar` (eos-pydantic has no such
// metadata), so `instance.config = value` is the validation error `no_such_attribute`
// where Python raises `AttributeError: 'config' is a ClassVar of ...` (case
// `configabc/assign_classvar`, skipped).
#[must_use]
pub fn settings_base_model() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        pydantic_base_model("SettingsBaseModel")
            .module(MODULE)
            .doc("Base model class for all settings configurations.")
            .build()
    })
}

/// `class <name>(SettingsBaseModel)`: the builder every settings model starts from, with
/// the config and the private `_uuid` of `PydanticBaseModel`, its module and its docstring.
#[must_use]
pub fn settings_model(name: &str, module: &str, doc: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .module(module)
        .doc(doc)
        .subclass_of(settings_base_model())
}
