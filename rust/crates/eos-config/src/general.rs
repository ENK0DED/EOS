//! `config/config.py:GeneralSettings` and what its defaults, validators and computed fields
//! read: the environment, the working folder, the platform folders and the path of the
//! configuration file (the class variable `ConfigEOS._config_file_path`), held by a
//! [`Context`] the classes of one configuration share.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use eos_commonsettings::runtime::SettingsConfig;
use eos_pydantic::ext::{PathObject, PathType};
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{ModelInstance, PyErrorValue, Value};
use eos_settings::eosconfig::{self, PathArg};
use eos_time::datetimeutil::{Formatted, Input, canonicalize_tz_name, to_timezone};

use crate::base::{extra, settings_model};

/// `Reference` of `config.py`: the referring setting and what it needs, e.g.
/// `("heat source 'hp'", "thermal zone 'living'")`.
pub type Reference = (String, String);

/// The general settings that `GeneralSettings.timezone` is derived from.
pub const ZONE_FIELDS: [&str; 3] = ["timezone_override", "latitude", "longitude"];

/// `SettingsBaseModel.config.general` as the models read it.
pub(crate) struct GeneralOf(pub Value);

impl SettingsConfig for GeneralOf {
    fn data_folder_path(&self) -> Option<PathBuf> {
        path_of(crate::base::attr(&self.0, "data_folder_path")).map(|path| path.text.into())
    }

    fn data_output_path(&self) -> Result<Value, PyErrorValue> {
        match &self.0 {
            Value::Model(general) => Ok(data_output_path(general)),
            _ => Err(PyErrorValue {
                class: "AttributeError".into(),
                message: "'ConfigEOS' object has no attribute 'general'".into(),
            }),
        }
    }

    fn general(&self) -> Option<Value> {
        Some(self.0.clone())
    }

    fn timezone(&self) -> Result<Option<String>, PyErrorValue> {
        match &self.0 {
            Value::Model(general) => timezone(general).map(|zone| match zone {
                Value::Str(name) if !name.is_empty() => Some(name),
                _ => None,
            }),
            _ => Ok(None),
        }
    }
}

/// What the classes of one configuration read from outside the models.
#[derive(Debug)]
pub struct Context {
    /// `os.environ`, in its order.
    pub environ: Vec<(String, String)>,
    /// `Path.cwd()`.
    pub cwd: PathBuf,
    /// `platformdirs.user_data_dir(APP_NAME, APP_AUTHOR)`.
    pub user_data_dir: String,
    /// `ConfigEOS._config_file_path`: set by the setup of the configuration.
    config_file_path: Mutex<Option<PathObject>>,
    /// `references` of the last `ThermalReferenceError`: an exception here holds no more
    /// than its class and its message.
    missing_references: Mutex<BTreeSet<Reference>>,
}

impl Context {
    /// A context without a configuration file yet.
    #[must_use]
    pub fn new(environ: Vec<(String, String)>, cwd: PathBuf, user_data_dir: String) -> Self {
        Self {
            environ,
            cwd,
            user_data_dir,
            config_file_path: Mutex::new(None),
            missing_references: Mutex::new(BTreeSet::new()),
        }
    }

    /// `references` of the last `ThermalReferenceError` a validation raised.
    #[must_use]
    pub fn missing_references(&self) -> BTreeSet<Reference> {
        self.missing_references
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps the `references` of a `ThermalReferenceError`.
    pub(crate) fn set_missing_references(&self, references: BTreeSet<Reference>) {
        *self
            .missing_references
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = references;
    }

    /// `ConfigEOS._config_file_path`.
    #[must_use]
    pub fn config_file_path(&self) -> Option<PathObject> {
        self.config_file_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `ConfigEOS._config_file_path = path`.
    pub fn set_config_file_path(&self, path: Option<PathObject>) {
        *self
            .config_file_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = path;
    }

    /// `configabc.py:is_home_assistant_addon()`.
    #[must_use]
    pub fn is_home_assistant_addon(&self) -> bool {
        eosconfig::is_home_assistant_addon(&self.environ)
    }

    /// `config.py:default_data_folder_path()`.
    ///
    /// # Errors
    ///
    /// See [`eosconfig::default_data_folder_path`].
    pub fn default_data_folder_path(&self) -> Result<PathObject, PyErrorValue> {
        eosconfig::default_data_folder_path(&self.environ, &self.user_data_dir, &self.cwd)
            .map_err(|error| settings_error(&error))
    }
}

/// An error of `eos-settings` as the exception Python raises.
#[must_use]
pub fn settings_error(error: &eos_settings::exceptions::Error) -> PyErrorValue {
    PyErrorValue {
        class: eos_numeric::PyException::class_name(error).to_owned(),
        message: error.to_string(),
    }
}

/// An error of `eos-time` as the exception Python raises.
#[must_use]
pub fn time_error(error: &eos_time::error::PyError) -> PyErrorValue {
    PyErrorValue {
        class: error.kind.name().to_owned(),
        message: error.message.clone(),
    }
}

/// The path a field holds, `None` for any other value.
#[must_use]
pub fn path_of(value: Option<&Value>) -> Option<PathObject> {
    match value {
        Some(Value::Ext(ext)) => ext.0.as_any().downcast_ref::<PathObject>().cloned(),
        _ => None,
    }
}

/// `GeneralSettings.validate_timezone_override` (after): the canonical name of a known
/// zone.
fn validate_timezone_override(value: &Value) -> Result<Value, FnError> {
    let Value::Str(name) = value else {
        return Ok(Value::None);
    };
    match eos_time::tz::timezone(name) {
        Ok(zone) => {
            let zone_name = zone.pendulum_name().unwrap_or_else(|| "UTC".to_owned());
            Ok(Value::from(canonicalize_tz_name(&zone_name)))
        }
        Err(_) => Err(FnError::Value(format!("Unknown timezone '{name}'."))),
    }
}

/// `GeneralSettings.validate_data_folder_path` (after): `/data` in the add-on, else the
/// folder created (`mkdir(parents=True, exist_ok=True)`) and returned as given.
fn validate_data_folder_path(context: &Context, value: &Value) -> Result<Value, FnError> {
    if context.is_home_assistant_addon() {
        return Ok(PathObject::new("/data", true).value());
    }
    let path = match value {
        Value::None => {
            return context
                .default_data_folder_path()
                .map(PathObject::value)
                .map_err(FnError::Other);
        }
        Value::Str(text) => PathObject::new(text, true),
        other => match path_of(Some(other)) {
            Some(path) => path,
            None => return Ok(other.clone()),
        },
    };
    let created = eosconfig::resolve(&path, &context.cwd).is_ok()
        && std::fs::create_dir_all(eos_settings::fs::on_disk(
            &context.cwd,
            std::path::Path::new(&path.text),
        ))
        .is_ok();
    if !created {
        return Err(FnError::Value(format!(
            "Data folder path '{}' is not a directory.",
            path.text
        )));
    }
    Ok(path.value())
}

/// The number an optional float field holds.
fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Float(f)) => Some(*f),
        Some(Value::Int(i)) => i.to_f64(),
        _ => None,
    }
}

/// `GeneralSettings.timezone`: the override, else the zone of the location (where both
/// coordinates are set, also to zero), else `None`.
///
/// # Errors
///
/// The `ValueError` of the location lookup.
pub fn timezone(model: &ModelInstance) -> Result<Value, PyErrorValue> {
    if let Some(Value::Str(name)) = model.get("timezone_override") {
        return Ok(Value::from(name.as_str()));
    }
    let (Some(latitude), Some(longitude)) = (
        number(model.get("latitude")),
        number(model.get("longitude")),
    ) else {
        return Ok(Value::None);
    };
    let location = Input::Tuple(vec![Input::Float(latitude), Input::Float(longitude)]);
    match to_timezone(&Input::None, &location, true, &Input::None) {
        Ok(Formatted::Text(name)) => Ok(Value::from(name)),
        Ok(Formatted::Value(zone)) => Ok(Value::from(zone.pendulum_name().unwrap_or_default())),
        Err(error) => Err(time_error(&error)),
    }
}

/// `GeneralSettings.data_output_path`: `/data/output` in the add-on, else
/// `get_absolute_path(data_folder_path, data_output_subpath)`.
#[must_use]
pub fn data_output_path(model: &ModelInstance) -> Value {
    if matches!(model.get("home_assistant_addon"), Some(Value::Bool(true))) {
        return PathObject::new("/data/output", true).value();
    }
    let base = path_of(model.get("data_folder_path")).map(PathArg::Path);
    let sub = path_of(model.get("data_output_subpath")).map(PathArg::Path);
    eosconfig::get_absolute_path(base.as_ref(), sub.as_ref()).map_or(Value::None, PathObject::value)
}

/// `AttributeError: 'NoneType' object has no attribute 'parent'` of a configuration whose
/// file path is not set yet.
fn no_config_file() -> PyErrorValue {
    PyErrorValue {
        class: "AttributeError".to_owned(),
        message: "'NoneType' object has no attribute 'parent'".to_owned(),
    }
}

/// `class GeneralSettings(SettingsBaseModel)` of the configuration of `context`.
#[must_use]
pub fn general_settings(context: &Arc<Context>) -> Arc<ModelClass> {
    let save_mode = eos_commonsettings::configabc::config_save_mode();
    let addon = Arc::clone(context);
    let data = Arc::clone(context);
    let validate = Arc::clone(context);
    let folder = Arc::clone(context);
    let file = Arc::clone(context);
    settings_model(
        "GeneralSettings",
        "akkudoktoreos.config.config",
        "General settings.",
    )
    .field(
        "config_save_mode",
        Type::Enum(Arc::clone(save_mode)),
        Field::default(save_mode.member("AUTOMATIC"))
            .json_schema_extra(extra(
                "Configuration file save mode for configuration changes ['MANUAL', \
                 'AUTOMATIC']. Defaults to 'AUTOMATIC'.",
                None,
            ))
            .examples(vec![Value::from("AUTOMATIC"), Value::from("MANUAL")]),
    )
    .field(
        "config_save_interval_sec",
        Type::Int,
        Field::default(60).ge(5).json_schema_extra(extra(
            "Automatic configuration file saving interval [seconds].",
            Some(vec![Value::from(60)]),
        )),
    )
    .field(
        "home_assistant_addon",
        Type::Bool,
        Field::factory("is_home_assistant_addon", move || {
            Value::Bool(addon.is_home_assistant_addon())
        })
        .json_schema_extra(extra("EOS is running as home assistant add-on.", None))
        .exclude(),
    )
    .field(
        "version",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .json_schema_extra(extra("Configuration file version.", None))
            .examples(vec![Value::from("0.0.0")]),
    )
    .field(
        "data_folder_path",
        PathType::annotation(),
        Field::try_factory("default_data_folder_path", move || {
            data.default_data_folder_path().map(PathObject::value)
        })
        .json_schema_extra(extra("Path to EOS data folder.", None)),
    )
    .field(
        "data_output_subpath",
        Type::optional(PathType::annotation()),
        Field::default("output")
            .validate_default(true)
            .json_schema_extra(extra("Sub-path for the EOS output data folder.", None)),
    )
    .field(
        "latitude",
        Type::optional(Type::Float),
        Field::default(52.52)
            .ge(-90.0)
            .le(90.0)
            .json_schema_extra(extra(
                "Latitude in decimal degrees between -90 and 90. North is positive (ISO \
                 19115) (°)",
                None,
            )),
    )
    .field(
        "longitude",
        Type::optional(Type::Float),
        Field::default(13.405)
            .ge(-180.0)
            .le(180.0)
            .json_schema_extra(extra(
                "Longitude in decimal degrees within -180 to 180 (°)",
                None,
            )),
    )
    .field(
        "timezone_override",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(extra(
            "IANA timezone name, e.g. 'Europe/Berlin'. If set, 'timezone' is this value \
             instead of the timezone looked up from latitude and longitude, and the lookup \
             data (~25 MB) is never loaded. Defaults to None (look up).",
            Some(vec![Value::None, Value::from("Europe/Berlin")]),
        )),
    )
    .field_validator(
        &["timezone_override"],
        "validate_timezone_override",
        FieldValidatorFn::After(Arc::new(|value, _| validate_timezone_override(value))),
    )
    .try_computed_field(
        "timezone",
        Type::optional(Type::Str),
        Some("Timezone: 'timezone_override' if set, else looked up from latitude and longitude."),
        timezone,
    )
    .computed_field(
        "data_output_path",
        Type::optional(PathType::annotation()),
        Some("Computed data_output_path based on data_folder_path."),
        data_output_path,
    )
    .try_computed_field(
        "config_folder_path",
        Type::optional(PathType::annotation()),
        Some("Path to EOS configuration directory."),
        move |_| {
            folder
                .config_file_path()
                .map(|path| eosconfig::parent(&path).value())
                .ok_or_else(no_config_file)
        },
    )
    .computed_field(
        "config_file_path",
        Type::optional(PathType::annotation()),
        Some("Path to EOS configuration file."),
        move |_| {
            file.config_file_path()
                .map_or(Value::None, PathObject::value)
        },
    )
    .field_validator(
        &["data_folder_path"],
        "validate_data_folder_path",
        FieldValidatorFn::After(Arc::new(move |value, _| {
            validate_data_folder_path(&validate, value)
        })),
    )
    .build()
}
