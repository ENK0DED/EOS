//! `akkudoktoreos/prediction/prediction.py`: the general prediction settings.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};

use crate::base::{schema_extra, settings_base_model};

/// `prediction.py:PredictionCommonSettings`.
#[must_use]
pub fn prediction_common_settings() -> Arc<ModelClass> {
    common().build()
}

fn common() -> ModelBuilder {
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
}

/// Native forecast options. Omit their defaults from Python-compatible dumps.
#[must_use]
pub fn native_settings() -> Arc<ModelClass> {
    common()
        .field(
            "price_lookback_days",
            Type::Int,
            Field::default(35_i64)
                .ge(1_i64)
                .le(365_i64)
                .omit_default()
                .json_schema_extra(schema_extra(
                    "Days of price history used for extrapolation.",
                    None,
                )),
        )
        .field(
            "keep_price_history",
            Type::Bool,
            Field::default(false)
                .omit_default()
                .json_schema_extra(schema_extra(
                    "Keep electricity prices and feed-in tariffs indefinitely in SQLite.",
                    None,
                )),
        )
        .build()
}
