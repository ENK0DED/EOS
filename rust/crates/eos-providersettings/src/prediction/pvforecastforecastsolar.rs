//! `akkudoktoreos/prediction/pvforecastforecastsolar.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `pvforecastforecastsolar.py:PVForecastForecastSolarCommonSettings`.
#[must_use]
pub fn pv_forecast_forecast_solar_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastForecastSolarCommonSettings",
        "akkudoktoreos.prediction.pvforecastforecastsolar",
        "Common settings for the Forecast.Solar PV forecast provider.",
    )
    .field(
        "api_key",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Forecast.Solar API key. Optional — the public endpoint works without a \
            key (lower rate limit).",
            Some(vec![Value::None, Value::from("your-forecast-solar-key")]),
        )),
    )
    .build()
}
