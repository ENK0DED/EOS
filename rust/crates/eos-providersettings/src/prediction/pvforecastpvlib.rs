//! `akkudoktoreos/prediction/pvforecastpvlib.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::settings_base_model;

/// `pvforecastpvlib.py:PVForecastPVLibCommonSettings`.
#[must_use]
pub fn pv_forecast_pv_lib_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastPVLibCommonSettings",
        "akkudoktoreos.prediction.pvforecastpvlib",
        "Common settings for pvforecast data calculation with PVLib.",
    )
    .build()
}
