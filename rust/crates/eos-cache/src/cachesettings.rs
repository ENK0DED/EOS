//! `core/cachesettings.py`: `CacheCommonSettings`, the `cache` part of the configuration.
//!
//! WAITING (configabc): the base class is `SettingsBaseModel` of `config/configabc.py`, a
//! `PydanticBaseModel` with one class variable `config: ClassVar[Any] = None` that
//! `ConfigEOS` sets. `configabc.py` is not ported: the model is declared on
//! [`pydantic_base_model`] (the same config and private `_uuid`), and [`path`] takes what
//! it reads of `self.config.general` as [`General`].

use std::sync::{Arc, OnceLock};

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::ext::{PathObject, PathType};
use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{Dict, Value};

/// `CacheCommonSettings.__module__`.
pub const MODULE: &str = "akkudoktoreos.core.cachesettings";

fn description(text: &str) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![(
        "description".to_owned(),
        Value::Str(text.to_owned()),
    )]))
}

/// The class `CacheCommonSettings`.
#[must_use]
pub fn cache_common_settings() -> Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            // WAITING (configabc): `SettingsBaseModel` with its ClassVar `config`.
            pydantic_base_model("CacheCommonSettings")
                .module(MODULE)
                .field(
                    "subpath",
                    Type::optional(PathType::annotation()),
                    Field::default("cache")
                        .validate_default(true)
                        .json_schema_extra(description(
                            "Sub-path for the EOS cache data directory.",
                        )),
                )
                .field(
                    "cleanup_interval",
                    Type::Float,
                    Field::default(5.0 * 60.0)
                        .ge(5.0)
                        .json_schema_extra(description(
                            "Intervall in seconds for EOS file cache cleanup.",
                        )),
                )
                .build()
        })
        .clone()
}

/// What `CacheCommonSettings.path()` reads of `self.config.general`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct General {
    /// The truth of `general.home_assistant_addon`.
    pub home_assistant_addon: bool,
    /// `str(general.data_folder_path)`, `None` for `None`.
    pub data_folder_path: Option<String>,
}

fn path_text(value: &Value) -> Option<String> {
    match value {
        Value::Ext(ext) => ext
            .0
            .as_any()
            .downcast_ref::<PathObject>()
            .map(|path| path.text.clone()),
        _ => None,
    }
}

/// `settings.path()`: `PosixPath('/data/cache')` for the Home Assistant add-on, else
/// `general.data_folder_path.joinpath(self.subpath)`, `None` without either.
///
/// # Errors
///
/// `AttributeError` for a value that is not a model with `subpath`; `Unported` for a
/// `subpath` that is not a path.
pub fn path(settings: &Value, general: &General) -> PyResult<Option<Value>> {
    if general.home_assistant_addon {
        return Ok(Some(PathObject::new("/data/cache", true).value()));
    }
    let Value::Model(model) = settings else {
        return Err(PyError::attribute(format!(
            "'{}' object has no attribute 'subpath'",
            settings.type_name()
        )));
    };
    let subpath = model
        .dict
        .iter()
        .find(|(key, _)| key == "subpath")
        .map(|(_, value)| value)
        .ok_or_else(|| {
            PyError::attribute("'CacheCommonSettings' object has no attribute 'subpath'")
        })?;
    let (Some(data), false) = (&general.data_folder_path, matches!(subpath, Value::None)) else {
        return Ok(None);
    };
    let sub =
        path_text(subpath).ok_or_else(|| PyError::unported("a subpath that is not a Path"))?;
    // `PurePath.joinpath`: an absolute part replaces what is before it.
    // A separator only where the folder has none: a root `/` or `//` stays as it is.
    let joined = if sub.starts_with('/') {
        sub
    } else if data.ends_with('/') {
        format!("{data}{sub}")
    } else {
        format!("{data}/{sub}")
    };
    Ok(Some(PathObject::new(&joined, true).value()))
}
