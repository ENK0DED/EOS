//! `akkudoktoreos/prediction/pvforecastsolcast.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `pvforecastsolcast.py:PVForecastSolcastCommonSettings`.
#[must_use]
pub fn pv_forecast_solcast_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastSolcastCommonSettings",
        "akkudoktoreos.prediction.pvforecastsolcast",
        "Common settings for the Solcast PV forecast provider.",
    )
    .field(
        "api_key",
        Type::Str,
        Field::default(Value::from("")).json_schema_extra(schema_extra(
            "Solcast API key (Bearer auth). Required.",
            Some(vec![Value::from("your-solcast-key")]),
        )),
    )
    .field(
        "site_id",
        Type::Str,
        Field::default(Value::from("")).json_schema_extra(schema_extra(
            "Solcast rooftop site (resource) id. Required.",
            Some(vec![Value::from("abcd-1234-efgh-5678")]),
        )),
    )
    .build()
}
