//! `akkudoktoreos/prediction/elecpricefixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `elecpricefixed.py:ElecPriceFixedCommonSettings`, without its one field: a time window
/// sequence of `config/configabc.py`, whose windows hold times and durations.
#[must_use]
pub fn elec_price_fixed_common_settings() -> Arc<ModelClass> {
    // DATE FIELDS WAITING: elecprice_marketprice_amt_kwh: ValueTimeWindowSequence =
    //     Field(default_factory=ValueTimeWindowSequence, json_schema_extra={...})
    // WAITING (eos-commonsettings): `ValueTimeWindowSequence` of `config/configabc.py`.
    settings_base_model(
        "ElecPriceFixedCommonSettings",
        "akkudoktoreos.prediction.elecpricefixed",
        "Common configuration settings for fixed electricity pricing.\n\nThis model defines a \
         fixed electricity price schedule using a sequence\nof time windows. Each window \
         specifies a time interval and the electricity\nprice applicable during that interval.",
    )
    .build()
}
