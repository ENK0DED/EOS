//! `akkudoktoreos/prediction/prediction.py`: the general prediction settings.

use std::sync::Arc;

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;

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
        .field(
            "weather_fallback_providers",
            Type::list(Type::Literal(
                ["OpenMeteo", "BrightSky", "ClearOutside"].map(Value::from).to_vec(),
            )),
            Field::factory("list", || Value::List(Vec::new()))
                .max_length(3)
                .omit_default()
                .json_schema_extra(schema_extra("Online weather providers to try in order after the selected service.", None)),
        )
        .field_validator(
            &["weather_fallback_providers"],
            "distinct_weather_services",
            FieldValidatorFn::After(Arc::new(|value, _| {
                if let Value::List(ids) = value {
                    for (n, id) in ids.iter().enumerate() {
                        if ids[..n].iter().any(|other| other.as_str_like() == id.as_str_like()) {
                            return Err(FnError::Value("Each fallback weather provider may appear only once.".into()));
                        }
                    }
                }
                Ok(value.clone())
            })),
        )
        .field(
            "weather_max_age_hours",
            Type::Int,
            Field::default(0_i64)
                .ge(0_i64)
                .le(24_i64)
                .omit_default()
                .json_schema_extra(schema_extra("Maximum age of a previous forecast after provider failure, in hours. Zero disables reuse.", None)),
        )
        .build()
}
