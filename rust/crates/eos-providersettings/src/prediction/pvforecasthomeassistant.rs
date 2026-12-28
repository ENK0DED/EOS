//! `akkudoktoreos/prediction/pvforecasthomeassistant.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `pvforecasthomeassistant.py:PVForecastHomeAssistantCommonSettings`.
#[must_use]
pub fn pv_forecast_home_assistant_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastHomeAssistantCommonSettings",
        "akkudoktoreos.prediction.pvforecasthomeassistant",
        "Common settings for pvforecast data from a Home Assistant entity.",
    )
    // Inherited from homeassistantaccess.py:HomeAssistantAccessSettings.
    .field(
        "base_url",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Base URL of the Home Assistant instance. Only required when EOS is not \
            running as a Home Assistant add-on (no SUPERVISOR_TOKEN available), \
            e.g. with Home Assistant Container.",
            Some(vec![Value::from("http://homeassistant.local:8123")]),
        )),
    )
    .field(
        "token",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Long-lived access token for the Home Assistant instance. Only required \
            when EOS is not running as a Home Assistant add-on.",
            Some(vec![Value::None]),
        )),
    )
    .field(
        "entity_id",
        Type::Str,
        Field::default(Value::from("sensor.pv_forecast")).json_schema_extra(schema_extra(
            "Home Assistant entity providing the PV forecast.",
            Some(vec![Value::from("sensor.pv1_power_now")]),
        )),
    )
    .field(
        "attribute",
        Type::Str,
        Field::default(Value::from("forecast")).json_schema_extra(schema_extra(
            "Entity attribute holding the forecast list.",
            Some(vec![Value::from("forecast")]),
        )),
    )
    .field(
        "datetime_key",
        Type::Str,
        Field::default(Value::from("datetime")).json_schema_extra(schema_extra(
            "Key for the timestamp in each forecast entry.",
            Some(vec![Value::from("datetime")]),
        )),
    )
    .field(
        "value_key",
        Type::Str,
        Field::default(Value::from("watts")).json_schema_extra(schema_extra(
            "Key for the AC power value in each forecast entry.",
            Some(vec![Value::from("watts")]),
        )),
    )
    .field(
        "value_unit",
        Type::Literal(vec![Value::from("W"), Value::from("kW")]),
        Field::default(Value::from("W")).json_schema_extra(schema_extra(
            "Unit of the forecast value. Converted to W internally.",
            Some(vec![Value::from("W"), Value::from("kW")]),
        )),
    )
    .build()
}
