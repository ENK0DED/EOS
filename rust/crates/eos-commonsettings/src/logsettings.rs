//! `core/logsettings.py` (`LoggingCommonSettings`) and `core/logabc.py`
//! (`LOGGING_LEVELS`).
//!
//! The logging helpers of `core/logging.py` are in `eos-core` (`logging`, `loguru`).

use std::sync::{Arc, OnceLock};

use eos_pydantic::ext::{PathObject, PathType};
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value};
use eos_time::pystr;

use crate::configabc::settings_model;
use crate::{extra, raised_in_validator, runtime};

/// The module of the class.
pub const MODULE: &str = "akkudoktoreos.core.logsettings";

/// `core/logabc.py:LOGGING_LEVELS`.
pub const LOGGING_LEVELS: [&str; 6] = ["TRACE", "DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];

/// `LoggingCommonSettings.validate_level` (after, `console_level` and `file_level`):
/// `None` and `NONE` in any case give `None`; a level of `LOGGING_LEVELS` in any case is
/// stored in upper case.
///
/// # Errors
///
/// `ValueError("Logging level <value> not supported")` of another text; the `TypeError`
/// of a value that is no str (which validation of `Optional[str]` never hands over); the
/// exception of formatting the value in either message (the `ValueError` of an int past
/// 4300 digits).
pub fn validate_level(value: &Value) -> Result<Value, FnError> {
    match value {
        Value::None => Ok(Value::None),
        _ => match value.as_str_like() {
            Some(text) => {
                let level = pystr::upper(text);
                if level == "NONE" {
                    return Ok(Value::None);
                }
                if !LOGGING_LEVELS.contains(&level.as_str()) {
                    // The f-string formats the object: a member of a str mixin shows
                    // `Class.NAME`.
                    let shown = value.try_str().map_err(raised_in_validator)?;
                    return Err(FnError::Value(format!(
                        "Logging level {shown} not supported"
                    )));
                }
                Ok(Value::from(level))
            }
            None => {
                // `format` of the value may raise (an int past 4300 digits).
                let shown = value.try_str().map_err(raised_in_validator)?;
                Err(FnError::Other(PyErrorValue {
                    class: "TypeError".to_owned(),
                    message: format!("Invalid {} of logging level {shown}", value.class_repr()),
                }))
            }
        },
    }
}

/// `pathlib.Path(base) / name`: the joined path, normalized as pathlib does.
pub(crate) fn join_path(base: &PathObject, name: &str) -> PathObject {
    let text = if base.text == "." {
        name.to_owned()
    } else if base.text.ends_with('/') {
        // A bare root (`/`, `//`) takes no second slash.
        format!("{}{name}", base.text)
    } else {
        format!("{}/{name}", base.text)
    };
    PathObject::new(&text, base.concrete)
}

/// `LoggingCommonSettings.file_path`: `SettingsBaseModel.config.general.data_output_path /
/// "eos.log"`, `None` where that raises (no configuration, no path).
#[must_use]
pub fn file_path() -> Value {
    let Some(config) = runtime::current().config.clone() else {
        // `None.general`: `AttributeError`, caught.
        return Value::None;
    };
    match config.data_output_path() {
        Ok(Value::Ext(ext)) => match ext.0.as_any().downcast_ref::<PathObject>() {
            Some(path) => join_path(path, "eos.log").value(),
            // `/` of another object raises `TypeError`, caught.
            None => Value::None,
        },
        // `None / "eos.log"` and the like raise `TypeError`, caught; so is the error of
        // the access.
        _ => Value::None,
    }
}

/// `class LoggingCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn logging_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let levels = || {
            Some(
                LOGGING_LEVELS
                    .iter()
                    .map(|level| Value::from(*level))
                    .collect(),
            )
        };
        settings_model("LoggingCommonSettings", MODULE, "Logging Configuration.")
            .field(
                "api_level",
                Type::optional(Type::Str),
                Field::default(Value::None)
                    .json_schema_extra(extra("Logging level for API response.", levels())),
            )
            .field(
                "console_level",
                Type::optional(Type::Str),
                Field::default(Value::None)
                    .json_schema_extra(extra("Logging level for logging to console.", levels())),
            )
            .field(
                "file_level",
                Type::optional(Type::Str),
                Field::default(Value::None)
                    .json_schema_extra(extra("Logging level for logging to file.", levels())),
            )
            .computed_field(
                "file_path",
                Type::optional(PathType::annotation()),
                Some("Computed log file path based on data output path."),
                |_| file_path(),
            )
            .field_validator(
                &["console_level", "file_level"],
                "validate_level",
                FieldValidatorFn::After(Arc::new(|value, _| validate_level(value))),
            )
            .build()
    })
}
