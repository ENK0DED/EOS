//! `akkudoktoreos/prediction/elecpriceakkudoktor.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `elecpriceakkudoktor.py:ElecPriceAkkudoktorCommonSettings`, without fields.
#[must_use]
pub fn elec_price_akkudoktor_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "ElecPriceAkkudoktorCommonSettings",
        "akkudoktoreos.prediction.elecpriceakkudoktor",
        "Common configuration settings for Akkodoktor electricity pricing.",
    )
    .build()
}
