//! `akkudoktoreos/prediction/feedintariffakkudoktor.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `feedintariffakkudoktor.py:FeedInTariffAkkudoktorCommonSettings`, without fields.
#[must_use]
pub fn feed_in_tariff_akkudoktor_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "FeedInTariffAkkudoktorCommonSettings",
        "akkudoktoreos.prediction.feedintariffakkudoktor",
        "Settings for the Akkudoktor feed-in tariff provider.\n\nThe public Akkudoktor price endpoint only needs the timezone already\nconfigured in ``general.timezone``, so no provider-specific values are\ncurrently required.",
    )
    .build()
}
