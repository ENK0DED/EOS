//! `akkudoktoreos/prediction/elecpricetibber.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `elecpricetibber.py:ElecPriceTibberCommonSettings`.
///
/// The access token is a plain `Optional[str]`, no `SecretStr`: `repr`, `str` and every
/// dump show it as it is.
#[must_use]
pub fn elec_price_tibber_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "ElecPriceTibberCommonSettings",
        "akkudoktoreos.prediction.elecpricetibber",
        "Common settings for the Tibber electricity price provider.",
    )
    .field(
        "access_token",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Tibber API access token.",
            Some(vec![Value::from("tibber_pat_...")]),
        )),
    )
    .field(
        "home_id",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Optional Tibber home id. If omitted, the first home with a subscription is used.",
            Some(vec![Value::from("00000000-0000-0000-0000-000000000000")]),
        )),
    )
    .build()
}
