//! `akkudoktoreos/prediction/weatherimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `weatherimport.py:WeatherImportCommonSettings`.
#[must_use]
pub fn weather_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "WeatherImportCommonSettings",
        module: "akkudoktoreos.prediction.weatherimport",
        doc: "Common settings for weather data import from file or JSON string.",
        file_path: (
            "Path to the file to import weather data from.",
            "/path/to/weather_data.json",
        ),
        json: (
            "JSON string, dictionary of weather forecast value lists.",
            r#"{"weather_temp_air": [18.3, 17.8, 16.9]}"#,
        ),
        validator: "validate_import_file_path",
    })
}
