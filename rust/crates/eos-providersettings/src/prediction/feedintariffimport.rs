//! `akkudoktoreos/prediction/feedintariffimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `feedintariffimport.py:FeedInTariffImportCommonSettings`.
#[must_use]
pub fn feed_in_tariff_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "FeedInTariffImportCommonSettings",
        module: "akkudoktoreos.prediction.feedintariffimport",
        doc: "Common settings for feed in tariff data import from file or JSON string.",
        file_path: (
            "Path to the file to import feed in tariff data from.",
            "/path/to/feedintariff.json",
        ),
        json: (
            "JSON string, dictionary of feed in tariff forecast value lists.",
            r#"{"fead_in_tariff_wh": [0.000078, 0.000078, 0.000023]}"#,
        ),
        validator: "validate_feedintariffimport_file_path",
    })
}
