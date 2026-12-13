//! `akkudoktoreos/prediction/elecfeefixed.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{fixed_schedule, settings_base_model};

/// `elecfeefixed.py:ElecFeeFixedCommonSettings`.
#[must_use]
pub fn elec_fee_fixed_common_settings() -> Arc<ModelClass> {
    let builder = settings_base_model(
        "ElecFeeFixedCommonSettings",
        "akkudoktoreos.prediction.elecfeefixed",
        "Common settings for fixed electricity fees.\n\nThis model defines a fixed electricity \
         fee schedule using a sequence\nof time windows. Each window specifies a time interval \
         and the electricity\nfee applicable during that interval.",
    );
    let builder = fixed_schedule(
        builder,
        "consumption_amt_kwh",
        "Sequence of time windows defining the total fixed per-kWh electricty fee charged \
         for consumed energy, accumulating all applicable fixed per-kWh charges (e.g. \
         network charge, metering fee, concession fee) into a single amount [amount/kWh]. \
         If not provided, no fixed per-kWh consumption fee is applied.",
        &[("00:00", "8 hours", 0.00288), ("08:00", "16 hours", 0.0034)],
    );
    let builder = fixed_schedule(
        builder,
        "consumption_percent_amt",
        "Sequence of time windows defining the total fixed electricity surcharge applied \
         as a percentage of the monetary amount already charged for consumed energy, \
         accumulating all applicable percentage-based surcharges (e.g. VAT, electricity \
         tax) into a single percentage [%]. This is a percentage of the fee amount, not a \
         per-kWh rate. If not provided, no percentage-based consumption surcharge is \
         applied.",
        &[("00:00", "24 hours", 19.0)],
    );
    let builder = fixed_schedule(
        builder,
        "feedin_amt_kwh",
        "Sequence of time windows defining the total deduction from feed-in energy per Wh \
         [amount/Wh]. This is the accumulation of all fixed per-Wh charges deducted from \
         feed-in energy - such as metering fees or grid-operator handling charges - into \
         a single amount. Applied after the percentage-based deduction, i.e. it reduces \
         the price by a flat amount per Wh rather than by a share of the raw price. If \
         not provided, no fixed per-kWh feed-in fee is applied.",
        &[("00:00", "8 hours", 0.00288), ("08:00", "16 hours", 0.0034)],
    );
    let builder = fixed_schedule(
        builder,
        "feedin_percent_amt",
        "Sequence of time windows defining the total percentage deducted from the raw \
         feed-in price (spot price) [%]. This is the accumulation of all percentage-based \
         deductions payable on the feed-in tariff - such as a marketing or balancing fee \
         retained by the aggregator - into a single percentage. It is applied as \
         `raw_price * (100 - percent) / 100`, i.e. it scales down the raw price rather \
         than adding a surcharge to it. If not provided, no percentage-based feed-in \
         deduction is applied.",
        &[("00:00", "24 hours", 19.0)],
    );
    builder.build()
}
