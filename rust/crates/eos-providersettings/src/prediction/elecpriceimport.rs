//! `akkudoktoreos/prediction/elecpriceimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `elecpriceimport.py:ElecPriceImportCommonSettings`.
#[must_use]
pub fn elec_price_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "ElecPriceImportCommonSettings",
        module: "akkudoktoreos.prediction.elecpriceimport",
        doc: "Common settings for elecprice data import from file or JSON String.",
        file_path: (
            "Path to the file to import elecprice data from.",
            "/path/to/prices.json",
        ),
        json: (
            "JSON string, dictionary of electricity price forecast value lists.",
            r#"{"elecprice_marketprice_wh": [0.0003384, 0.0003318, 0.0003284]}"#,
        ),
        validator: "validate_import_file_path",
    })
}
