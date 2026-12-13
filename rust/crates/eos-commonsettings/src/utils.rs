//! `utils/utils.py`: `UtilsCommonSettings`. `NumpyEncoder`, the other content of the
//! file, is ported in `eos_coremodel::utils`.

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::ModelClass;

use crate::configabc::settings_model;

/// The module of the class.
pub const MODULE: &str = "akkudoktoreos.utils.utils";

/// `class UtilsCommonSettings(SettingsBaseModel)`: no fields.
#[must_use]
pub fn utils_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        settings_model("UtilsCommonSettings", MODULE, "Utils Configuration.").build()
    })
}
