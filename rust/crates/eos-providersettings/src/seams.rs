//! What the settings models read from elsewhere in the reference, one trait per source.
//!
//! The validators and computed fields of the reference ask module functions and
//! singletons. Here each such source is a trait that another package implements; the
//! model functions take it as an argument and the closures of the class keep it.

/// The provider base classes of `prediction/prediction.py:prediction_provider_ids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    /// `prediction/elecpriceabc.py:ElecPriceProvider`.
    ElecPrice,
    /// `prediction/elecfeeabc.py:ElecFeeProvider`.
    ElecFee,
    /// `prediction/feedintariffabc.py:FeedInTariffProvider`.
    FeedInTariff,
    /// `prediction/loadabc.py:LoadProvider`.
    Load,
    /// `prediction/weatherabc.py:WeatherProvider`.
    Weather,
    /// `prediction/pvforecastabc.py:PVForecastProvider`.
    PVForecast,
}

impl ProviderKind {
    /// The name of the provider base class.
    #[must_use]
    pub fn class_name(self) -> &'static str {
        match self {
            Self::ElecPrice => "ElecPriceProvider",
            Self::ElecFee => "ElecFeeProvider",
            Self::FeedInTariff => "FeedInTariffProvider",
            Self::Load => "LoadProvider",
            Self::Weather => "WeatherProvider",
            Self::PVForecast => "PVForecastProvider",
        }
    }
}

// WAITING (eos-prediction): the provider classes of `prediction/prediction.py`
// (`PredictionProviderType`) and their `provider_id()` are ported with the providers.
/// `prediction/prediction.py:prediction_provider_ids(provider_type)`: the ids of the
/// provider classes of `PredictionProviderType` derived from the base class of `kind`,
/// in the order of that union. It needs no prediction instance, so the settings call it
/// while the configuration is created.
pub trait PredictionProviderIds: Send + Sync {
    /// The provider ids of `kind`, in the order of `PredictionProviderType`.
    fn prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String>;
}
