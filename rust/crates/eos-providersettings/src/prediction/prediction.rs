//! `akkudoktoreos/prediction/prediction.py`: the general prediction settings.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};

use crate::base::{schema_extra, settings_base_model};

/// `prediction.py:PredictionCommonSettings`.
#[must_use]
pub fn prediction_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PredictionCommonSettings",
        "akkudoktoreos.prediction.prediction",
        "General Prediction Configuration.",
    )
    .field(
        "hours",
        Type::optional(Type::Int),
        Field::default(48_i64)
            .ge(0_i64)
            .json_schema_extra(schema_extra(
                "Number of hours into the future for predictions",
                None,
            )),
    )
    .field(
        "historic_hours",
        Type::optional(Type::Int),
        Field::default(48_i64)
            .ge(0_i64)
            .json_schema_extra(schema_extra(
                "Number of hours into the past for historical predictions data",
                None,
            )),
    )
    .build()
}
