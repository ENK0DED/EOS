//! `akkudoktoreos/prediction/pvforecastvrm.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `pvforecastvrm.py:PVForecastVrmCommonSettings`.
#[must_use]
pub fn pv_forecast_vrm_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastVrmCommonSettings",
        "akkudoktoreos.prediction.pvforecastvrm",
        "Common settings for PV forecast VRM API.",
    )
    .field(
        "token",
        Type::Str,
        Field::default(Value::from("your-token")).json_schema_extra(schema_extra(
            "Access token for connecting to the Victron Remote Management (VRM) API",
            Some(vec![Value::from("your-token")]),
        )),
    )
    .field(
        "site_id",
        Type::Int,
        Field::default(Value::from(12345_i64)).json_schema_extra(schema_extra(
            "VRM-Installation-ID",
            Some(vec![Value::from(12345_i64)]),
        )),
    )
    .build()
}
