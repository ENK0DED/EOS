//! `akkudoktoreos/prediction/weather.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{CommonTexts, common_settings_head, common_settings_tail, nested_field};
use crate::seams::{PredictionProviderIds, ProviderKind};

/// `weather.py:WeatherCommonSettings`, with `weather_provider_ids()`
/// (`prediction_provider_ids(WeatherProvider)`) from `provider_ids`.
#[must_use]
pub fn weather_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    weatherimport: &Arc<ModelClass>,
) -> Arc<ModelClass> {
    let texts = CommonTexts {
        name: "WeatherCommonSettings",
        module: "akkudoktoreos.prediction.weather",
        doc: "Weather Forecast Configuration.",
        provider: (
            "Weather provider id of provider to be used.",
            &["WeatherImport"],
        ),
        providers_doc: "Available weather provider ids.",
        what: "weather",
    };
    let builder = nested_field(
        common_settings_head(&texts),
        "weatherimport",
        weatherimport,
        "Weather import provider settings",
    );
    common_settings_tail(builder, &texts, provider_ids, ProviderKind::Weather)
}
