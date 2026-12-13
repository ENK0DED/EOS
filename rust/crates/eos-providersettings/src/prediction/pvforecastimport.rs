//! `akkudoktoreos/prediction/pvforecastimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `pvforecastimport.py:PVForecastImportCommonSettings`.
#[must_use]
pub fn pv_forecast_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "PVForecastImportCommonSettings",
        module: "akkudoktoreos.prediction.pvforecastimport",
        doc: "Common settings for pvforecast data import from file or JSON string.",
        file_path: (
            "Path to the file to import PV forecast data from.",
            "/path/to/pvforecast.json",
        ),
        json: (
            "JSON string, dictionary of PV forecast value lists.",
            r#"{"pvforecast_ac_power": [0, 8.05, 352.91]}"#,
        ),
        validator: "validate_import_file_path",
    })
}
