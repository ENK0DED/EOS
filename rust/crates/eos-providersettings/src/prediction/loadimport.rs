//! `akkudoktoreos/prediction/loadimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `loadimport.py:LoadImportCommonSettings`.
#[must_use]
pub fn load_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "LoadImportCommonSettings",
        module: "akkudoktoreos.prediction.loadimport",
        doc: "Common settings for load data import from file or JSON string.",
        file_path: (
            "Path to the file to import load data from.",
            "/path/to/yearly_load.json",
        ),
        json: (
            "JSON string, dictionary of load forecast value lists.",
            r#"{"loadforecast_power_w": [676.71, 876.19, 527.13]}"#,
        ),
        validator: "validate_loadimport_file_path",
    })
}
