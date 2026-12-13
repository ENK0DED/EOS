//! `akkudoktoreos/prediction/feedintariffsmard.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `feedintariffsmard.py:FeedInTariffSMARDCommonSettings`, without fields.
#[must_use]
pub fn feed_in_tariff_smard_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "FeedInTariffSMARDCommonSettings",
        "akkudoktoreos.prediction.feedintariffsmard",
        "Settings for SMARD feed-in prices shared with ``elecprice.smard``.",
    )
    .build()
}
