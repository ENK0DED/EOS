//! `akkudoktoreos/measurement/batterycapacity.py`: the settings of the capacity estimate.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::settings_base_model;
use crate::measurement::household::str_literal;

/// `batterycapacity.py:BatteryCapacityEstimationSettings`.
#[must_use]
pub fn battery_capacity_estimation_settings() -> Arc<ModelClass> {
    settings_base_model(
        "BatteryCapacityEstimationSettings",
        "akkudoktoreos.measurement.batterycapacity",
        "Only a battery-terminal DC power channel is supported, not inverter AC.",
    )
    .field("power_key", Type::Str, Field::required().min_length(1))
    .field(
        "positive_power",
        str_literal(&["charging", "discharging"]),
        Field::required(),
    )
    .field(
        "measurement_boundary",
        str_literal(&["battery_dc"]),
        Field::default(Value::from("battery_dc")),
    )
    .field(
        "min_soc_change_percentage",
        Type::Float,
        Field::default(Value::from(20_i64)).gt(0_i64).le(100_i64),
    )
    .field(
        "max_duration_hours",
        Type::Float,
        Field::default(Value::from(168_i64)).gt(0_i64).le(744_i64),
    )
    .build()
}
