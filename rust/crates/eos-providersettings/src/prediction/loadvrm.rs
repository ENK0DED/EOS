//! `akkudoktoreos/prediction/loadvrm.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{schema_extra, settings_base_model};

/// `loadvrm.py:LoadVrmCommonSettings`. The token is a plain `str` with the default
/// `"your-token"`: `repr` and the dumps show it.
#[must_use]
pub fn load_vrm_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "LoadVrmCommonSettings",
        "akkudoktoreos.prediction.loadvrm",
        "Common settings for load forecast VRM API.",
    )
    .field(
        "token",
        Type::Str,
        Field::default("your-token").json_schema_extra(schema_extra(
            "Access token for connecting to the Victron Remote Management (VRM) API",
            Some(vec![Value::from("your-token")]),
        )),
    )
    .field(
        "site_id",
        Type::Int,
        Field::default(12345_i64).json_schema_extra(schema_extra(
            "VRM-Installation-ID",
            Some(vec![Value::from(12345_i64)]),
        )),
    )
    .build()
}
