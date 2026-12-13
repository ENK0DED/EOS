//! `akkudoktoreos/prediction/elecpricesmard.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `elecpricesmard.py:ElecPriceSMARDCommonSettings`.
#[must_use]
pub fn elec_price_smard_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "ElecPriceSMARDCommonSettings",
        "akkudoktoreos.prediction.elecpricesmard",
        "Common settings for the direct SMARD electricity-price provider.",
    )
    .field(
        "filter_id",
        Type::Int,
        Field::default(4169_i64)
            .gt(0_i64)
            .json_schema_extra(schema_extra(
                "SMARD filter id for the German/Luxembourg day-ahead price.",
                Some(vec![Value::from(4169_i64)]),
            )),
    )
    .field(
        "region",
        Type::Str,
        Field::default("DE")
            .min_length(2)
            .json_schema_extra(schema_extra(
                "SMARD market region used in the chart-data endpoint.",
                Some(vec![Value::from("DE")]),
            )),
    )
    .build()
}
