//! The preset catalog of `devices/heatpump.py`: `_read_catalog`, `list_heat_pump_presets`
//! and `get_heat_pump_preset`.
//!
//! The reference reads `heatpumppresets.json`, `heatpumpmanufacturerpresets.json` and
//! `heatpumpmeasuredpresets.json` from its package folder (`files("akkudoktoreos").joinpath(name).read_text("utf-8")`) on
//! every call. [`CatalogFiles`] stands for that folder; [`PackageFolder`] reads a folder of
//! the file system with `eos-core`'s pathlib.

use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::error::PyError;
use eos_coremodel::pyjson;
use eos_pydantic::value::Value;

use super::models::{HeatPumpProfile, Validated};
use crate::error::{Error, Result};

/// The names of the catalog files, in the order the reference reads them.
pub const CATALOG_FILES: [&str; 3] = [
    "heatpumppresets.json",
    "heatpumpmanufacturerpresets.json",
    "heatpumpmeasuredpresets.json",
];

/// The package folder of the catalog files.
pub trait CatalogFiles {
    /// `files("akkudoktoreos").joinpath(name).read_text("utf-8")`.
    ///
    /// # Errors
    ///
    /// The `OSError` of reading (`FileNotFoundError` with the path), the
    /// `UnicodeDecodeError` of the text.
    fn read_text(&self, name: &str) -> std::result::Result<String, PyError>;
}

/// A package folder of the file system.
#[derive(Debug, Clone)]
pub struct PackageFolder {
    fs: Fs,
    folder: PyPath,
}

impl PackageFolder {
    /// The folder `folder` (as `files("akkudoktoreos")` gives it), read with `fs`.
    #[must_use]
    pub fn new(fs: Fs, folder: PyPath) -> Self {
        Self { fs, folder }
    }
}

impl CatalogFiles for PackageFolder {
    fn read_text(&self, name: &str) -> std::result::Result<String, PyError> {
        self.fs
            .read_text(&self.folder.join(name))
            .map_err(PyError::from)
    }
}

/// The name of the type of a JSON value, as Python's messages give it.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::None => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::List(_) => "list",
        Value::Dict(_) => "dict",
        _ => "object",
    }
}

/// `data["profiles"]` of a loaded JSON value.
fn profiles(data: &Value) -> Result<&Value> {
    match data {
        Value::Dict(dict) => dict
            .iter()
            .find(|(key, _)| matches!(key, Value::Str(text) if text == "profiles"))
            .map(|(_, value)| value)
            .ok_or_else(|| Error::Py(PyError::key("profiles"))),
        Value::List(_) => Err(Error::Py(PyError::type_error(
            "list indices must be integers or slices, not str",
        ))),
        Value::Str(_) => Err(Error::Py(PyError::type_error(
            "string indices must be integers, not 'str'",
        ))),
        other => Err(Error::Py(PyError::type_error(format!(
            "'{}' object is not subscriptable",
            type_name(other)
        )))),
    }
}

/// `_read_catalog()`: the profiles of all files by identifier, in the order of the files.
///
/// # Errors
///
/// The errors of reading a file, `JSONDecodeError`, `KeyError('profiles')`, the
/// `TypeError` and `AttributeError` of JSON values of another shape,
/// `ValueError("Duplicate catalog profile identifier")` and the `ValidationError` of a
/// profile.
pub fn read_catalog(
    files: &impl CatalogFiles,
) -> Result<Vec<(String, Validated<HeatPumpProfile>)>> {
    let mut result: Vec<(String, Validated<HeatPumpProfile>)> = Vec::new();
    for name in CATALOG_FILES {
        // WAITING (eos-coremodel): `pyjson::loads` reads at most 500 nested containers
        // (Python's limit is its recursion limit: 500 arrays in an unused key decode
        // there) and refuses a lone surrogate escape (`"\udc00"`, which a `String` cannot
        // hold) with `LoneSurrogate`; see `rust/PORTING.md`, section `eos-heatpump`.
        let data = pyjson::loads(&files.read_text(name)?)?;
        let items = match profiles(&data)? {
            Value::Dict(items) => items,
            value => {
                return Err(Error::Py(PyError::attribute(format!(
                    "'{}' object has no attribute 'items'",
                    type_name(value)
                ))));
            }
        };
        for (key, value) in items.iter() {
            let Value::Str(key) = key else {
                return Err(Error::Unported(
                    "a catalog key that is not a str".to_owned(),
                ));
            };
            if result.iter().any(|(known, _)| known == key) {
                return Err(Error::value("Duplicate catalog profile identifier"));
            }
            result.push((key.clone(), Validated::validate(value)?));
        }
    }
    Ok(result)
}

/// `list_heat_pump_presets()`: the sorted catalog identifiers.
///
/// # Errors
///
/// The errors of [`read_catalog`].
pub fn list_heat_pump_presets(files: &impl CatalogFiles) -> Result<Vec<String>> {
    let mut identifiers: Vec<String> = read_catalog(files)?
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    // Python compares str by code points, as Rust compares UTF-8 bytes.
    identifiers.sort();
    Ok(identifiers)
}

/// `get_heat_pump_preset(preset_id)`: the profile of a catalog identifier.
///
/// A `KeyError` inside the `try` becomes `ValueError(f"Unknown heat-pump preset: {id}")`
/// raised from it: also the `KeyError('profiles')` of a file without profiles.
///
/// # Errors
///
/// The errors of [`read_catalog`] other than `KeyError`, and the `ValueError` of an
/// unknown identifier.
pub fn get_heat_pump_preset(
    files: &impl CatalogFiles,
    preset_id: &str,
) -> Result<Validated<HeatPumpProfile>> {
    let unknown = |cause: PyError| {
        Error::Py(
            PyError::value(format!("Unknown heat-pump preset: {preset_id}")).from_cause(cause),
        )
    };
    let catalog = match read_catalog(files) {
        Ok(catalog) => catalog,
        Err(Error::Py(error)) if error.is("KeyError") => return Err(unknown(error)),
        Err(error) => return Err(error),
    };
    catalog
        .into_iter()
        .find(|(key, _)| key == preset_id)
        .map(|(_, profile)| profile)
        .ok_or_else(|| unknown(PyError::key(preset_id)))
}
