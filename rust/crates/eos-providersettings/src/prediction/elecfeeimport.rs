//! `akkudoktoreos/prediction/elecfeeimport.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{ImportTexts, import_settings};

/// `elecfeeimport.py:ElecFeeImportCommonSettings`.
#[must_use]
pub fn elec_fee_import_common_settings() -> Arc<ModelClass> {
    import_settings(&ImportTexts {
        name: "ElecFeeImportCommonSettings",
        module: "akkudoktoreos.prediction.elecfeeimport",
        doc: "Common settings for elecfee data import from file or JSON String.",
        file_path: (
            "Path to the file to import elecfee data from.",
            "/path/to/prices.json",
        ),
        json: (
            "JSON string, dictionary of electricity fee forecast value lists.",
            r#"{"elecfee_consumption_amt_wh": [0.0003384, 0.0003318, 0.0003284]}"#,
        ),
        validator: "validate_import_file_path",
    })
}
