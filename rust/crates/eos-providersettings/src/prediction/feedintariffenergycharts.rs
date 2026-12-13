//! `akkudoktoreos/prediction/feedintariffenergycharts.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{EnumClass, Value};

use crate::base::{schema_extra, settings_base_model};
use crate::prediction::elecpriceenergycharts::BIDDING_ZONE_DESCRIPTION;

/// `feedintariffenergycharts.py:FeedInTariffEnergyChartsCommonSettings`, on the bidding
/// zones of `elecpriceenergycharts.py` (the default stays the member `DE_LU`).
#[must_use]
pub fn feed_in_tariff_energy_charts_common_settings(zones: &Arc<EnumClass>) -> Arc<ModelClass> {
    settings_base_model(
        "FeedInTariffEnergyChartsCommonSettings",
        "akkudoktoreos.prediction.feedintariffenergycharts",
        "Common settings for Energy-Charts feed-in tariff provider.",
    )
    .field(
        "bidding_zone",
        Type::Enum(Arc::clone(zones)),
        Field::default(zones.member("DE_LU")).json_schema_extra(schema_extra(
            BIDDING_ZONE_DESCRIPTION,
            Some(vec![Value::from("DE-LU")]),
        )),
    )
    .build()
}
