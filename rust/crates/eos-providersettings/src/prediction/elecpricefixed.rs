//! `akkudoktoreos/prediction/elecpricefixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{fixed_schedule, settings_base_model};

/// `elecpricefixed.py:ElecPriceFixedCommonSettings`.
#[must_use]
pub fn elec_price_fixed_common_settings() -> Arc<ModelClass> {
    let builder = settings_base_model(
        "ElecPriceFixedCommonSettings",
        "akkudoktoreos.prediction.elecpricefixed",
        "Common configuration settings for fixed electricity pricing.\n\nThis model defines a \
         fixed electricity price schedule using a sequence\nof time windows. Each window \
         specifies a time interval and the electricity\nprice applicable during that interval.",
    );
    let builder = fixed_schedule(
        builder,
        "elecprice_marketprice_amt_kwh",
        "Sequence of time windows defining the fixed price schedule. If not provided, no \
         fixed pricing is applied.",
        &[("00:00", "8 hours", 0.288), ("08:00", "16 hours", 0.34)],
    );
    builder.build()
}
