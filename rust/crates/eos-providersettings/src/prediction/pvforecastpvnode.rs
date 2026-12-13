//! `akkudoktoreos/prediction/pvforecastpvnode.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `pvforecastpvnode.py:PVForecastPVNodeCommonSettings`.
#[must_use]
pub fn pv_forecast_pv_node_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastPVNodeCommonSettings",
        "akkudoktoreos.prediction.pvforecastpvnode",
        "Common settings for the pvnode.com PV forecast provider.",
    )
    .field(
        "api_key",
        Type::Str,
        Field::default(Value::from("")).json_schema_extra(schema_extra(
            "pvnode.com API key (Bearer auth). Required.",
            Some(vec![Value::from("pvn_live_xxxxxxxxxxxxxxxx")]),
        )),
    )
    .field(
        "site_id",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "pvnode.com site id of the saved plant ('Anlagen-ID'). When set, the \
            saved (possibly calibrated) site is used. Leave empty to send the \
            configured pvforecast.planes inline instead.",
            Some(vec![Value::from("abcd-1234")]),
        )),
    )
    .field(
        "forecast_days",
        Type::Int,
        Field::default(Value::from(2_i64))
            .ge(1_i64)
            .le(7_i64)
            .json_schema_extra(schema_extra(
                "Forecast horizon in days (1-7, capped by the pvnode plan).",
                Some(vec![Value::from(2_i64)]),
            )),
    )
    .build()
}
