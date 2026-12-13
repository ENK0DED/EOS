//! `akkudoktoreos/prediction/elecfeefixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `elecfeefixed.py:ElecFeeFixedCommonSettings`, without its four fields: time window
/// sequences of `config/configabc.py`, whose windows hold times and durations.
#[must_use]
pub fn elec_fee_fixed_common_settings() -> Arc<ModelClass> {
    // DATE FIELDS WAITING (each `Field(default_factory=ValueTimeWindowSequence,
    // json_schema_extra={...})`):
    //     consumption_amt_kwh: ValueTimeWindowSequence
    //     consumption_percent_amt: ValueTimeWindowSequence
    //     feedin_amt_kwh: ValueTimeWindowSequence
    //     feedin_percent_amt: ValueTimeWindowSequence
    // WAITING (eos-commonsettings): `ValueTimeWindowSequence` of `config/configabc.py`.
    settings_base_model(
        "ElecFeeFixedCommonSettings",
        "akkudoktoreos.prediction.elecfeefixed",
        "Common settings for fixed electricity fees.\n\nThis model defines a fixed electricity \
         fee schedule using a sequence\nof time windows. Each window specifies a time interval \
         and the electricity\nfee applicable during that interval.",
    )
    .build()
}
