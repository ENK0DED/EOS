//! `akkudoktoreos/prediction/loadakkudoktor.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `loadakkudoktor.py:LoadAkkudoktorCommonSettings`.
#[must_use]
pub fn load_akkudoktor_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "LoadAkkudoktorCommonSettings",
        "akkudoktoreos.prediction.loadakkudoktor",
        "Common settings for load data import from file.",
    )
    .field(
        "loadakkudoktor_year_energy_kwh",
        Type::optional(Type::Float),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Yearly energy consumption (kWh).",
            Some(vec![Value::from(40421_i64)]),
        )),
    )
    .build()
}
