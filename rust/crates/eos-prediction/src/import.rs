//! `_update_data` of the six `prediction/*import.py` providers.

use crate::prediction::{Prediction, Update};
use eos_config::base::attr;
use eos_core::pathlib::{Fs, PyPath};
use eos_data::{DataError, Result, import::ImportOptions};
use eos_pydantic::value::Value;

const IMPORTS: &[(&str, &str, &str)] = &[
    ("WeatherImport", "weather", "weatherimport"),
    ("ElecFeeImport", "elecfee", "elecfeeimport"),
    ("ElecPriceImport", "elecprice", "elecpriceimport"),
    ("FeedInTariffImport", "feedintariff", "feedintariffimport"),
    ("LoadImport", "load", "loadimport"),
    ("PVForecastImport", "pvforecast", "pvforecastimport"),
];

/// Whether the registry installs a dataframe import handler for this provider.
pub fn supports_import(id: &str) -> bool {
    IMPORTS.iter().any(|entry| entry.0 == id)
}

pub(crate) fn register(p: &mut Prediction) -> Result<()> {
    for &(id, section, field) in IMPORTS {
        p.set_updater(id, move |u| update(u, section, field))?;
    }
    Ok(())
}

fn update(u: &mut Update<'_, '_>, section: &str, field: &str) -> Result<()> {
    let config = u.inputs.config;
    let settings = config.section(section).and_then(|v| attr(v, field));
    let Some(settings) = settings.filter(|v| !matches!(v, Value::None)) else {
        return match section {
            "weather" | "pvforecast" | "feedintariff" => Ok(()),
            _ => Err(DataError::new(
                "AttributeError",
                "'NoneType' object has no attribute 'import_file_path'",
            )),
        };
    };
    let options = ImportOptions {
        key_prefix: section.into(),
        ems_start: u.inputs.start.cloned(),
        replace_covered: true,
        ..Default::default()
    };
    if let Some(path) = attr(settings, "import_file_path").filter(|v| !matches!(v, Value::None)) {
        // The reference checks the nested field, then mistakenly accesses the
        // import settings on ConfigEOS itself. It fails before processing inline JSON.
        if section == "feedintariff" {
            return Err(DataError::new(
                "AttributeError",
                "'ConfigEOS' object has no attribute 'feedintariffimport'",
            ));
        }
        let path = config
            .value_json_data(path)
            .map_err(DataError::from_model)?;
        let text = path
            .as_str_like()
            .ok_or_else(|| DataError::type_error("Expected an import file path"))?;
        u.base
            .sequence
            .import_from_file(&Fs::new(config.cwd()), &PyPath::new(text), &options)?;
    }
    if let Some(text) = attr(settings, "import_json").and_then(Value::as_str_like)
        && (section == "pvforecast" || !text.is_empty())
    {
        u.base.sequence.import_from_json(text, &options)?;
    }
    Ok(())
}
