//! `akkudoktoreos/prediction/feedintariffdvhubonline.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `feedintariffdvhubonline.py:FeedInTariffDvhubOnlineCommonSettings`. The base URL is a
/// plain `str`: no check of its form.
#[must_use]
pub fn feed_in_tariff_dvhub_online_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "FeedInTariffDvhubOnlineCommonSettings",
        "akkudoktoreos.prediction.feedintariffdvhubonline",
        "Common settings for the dvhub.online feed-in tariff provider.",
    )
    .field(
        "base_url",
        Type::Str,
        Field::default("https://dvhub.online").json_schema_extra(schema_extra(
            "Base URL of the dvhub.online price API.",
            Some(vec![Value::from("https://dvhub.online")]),
        )),
    )
    .field(
        "zone",
        Type::Str,
        Field::default("DE-LU").json_schema_extra(schema_extra(
            "Bidding zone passed to the dvhub.online price API.",
            Some(vec![Value::from("DE-LU")]),
        )),
    )
    .build()
}
