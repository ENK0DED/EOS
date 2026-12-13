//! `akkudoktoreos/prediction/feedintarifftibber.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `feedintarifftibber.py:FeedInTariffTibberCommonSettings`, without fields.
#[must_use]
pub fn feed_in_tariff_tibber_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "FeedInTariffTibberCommonSettings",
        "akkudoktoreos.prediction.feedintarifftibber",
        "Settings for the Tibber feed-in tariff provider.\n\nAuthentication is shared with ``elecprice.tibber`` so the access token and\nhome id do not have to be configured twice.",
    )
    .build()
}
