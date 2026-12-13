//! `prediction/weather.py`: weather provider selection.

use crate::{weatherbrightsky, weatherclearoutside, weatheropenmeteo};
pub use eos_providersettings::prediction::weather::weather_common_settings;

/// `weather_provider_ids()` in the order of `PredictionProviderType`, including
/// the import provider registered by the prediction framework.
#[must_use]
pub fn weather_provider_ids() -> [&'static str; 4] {
    [
        weatherbrightsky::PROVIDER_ID,
        weatherclearoutside::PROVIDER_ID,
        "WeatherImport",
        weatheropenmeteo::PROVIDER_ID,
    ]
}

/// `weatherabc.py:WeatherProvider.enabled` on `WeatherCommonSettings.provider`.
#[must_use]
pub fn enabled(id: &str, provider: Option<&str>) -> bool {
    provider == Some(id)
}
