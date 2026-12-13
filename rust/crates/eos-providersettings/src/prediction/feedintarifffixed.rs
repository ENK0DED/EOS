//! `akkudoktoreos/prediction/feedintarifffixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{fixed_schedule, settings_base_model};

/// `feedintarifffixed.py:FeedInTariffFixedCommonSettings`.
#[must_use]
pub fn feed_in_tariff_fixed_common_settings() -> Arc<ModelClass> {
    let builder = settings_base_model(
        "FeedInTariffFixedCommonSettings",
        "akkudoktoreos.prediction.feedintarifffixed",
        "Common settings for elecprice fixed price.",
    );
    let builder = fixed_schedule(
        builder,
        "feed_in_tariff_amt_kwh",
        "Sequence of time windows defining the electricity feed in tariff [amount/kWh]. \
         If not provided, no fixed feed in tariff is applied.",
        &[("00:00", "8 hours", 0.028), ("08:00", "16 hours", 0.034)],
    );
    builder.build()
}
