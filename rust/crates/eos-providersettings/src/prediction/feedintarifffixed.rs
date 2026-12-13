//! `akkudoktoreos/prediction/feedintarifffixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `feedintarifffixed.py:FeedInTariffFixedCommonSettings`, without its one field: a time
/// window sequence of `config/configabc.py`, whose windows hold times and durations.
#[must_use]
pub fn feed_in_tariff_fixed_common_settings() -> Arc<ModelClass> {
    // DATE FIELDS WAITING: feed_in_tariff_amt_kwh: ValueTimeWindowSequence =
    //     Field(default_factory=ValueTimeWindowSequence, json_schema_extra={...})
    // WAITING (eos-commonsettings): `ValueTimeWindowSequence` of `config/configabc.py`.
    settings_base_model(
        "FeedInTariffFixedCommonSettings",
        "akkudoktoreos.prediction.feedintarifffixed",
        "Common settings for elecprice fixed price.",
    )
    .build()
}
