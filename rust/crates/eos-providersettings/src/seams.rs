//! What the settings models read from elsewhere in the reference, one trait per source.
//!
//! The validators and computed fields of the reference ask module functions and
//! singletons. Here each such source is a trait that another package implements; the
//! model functions take it as an argument and the closures of the class keep it.

use std::sync::Arc;

use eos_pydantic::value::PyErrorValue;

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

// WAITING (eos-dataabc): `core/dataabc.py:DataRecord` is ported there.
/// The test of `measurement/measurement.py:MeasurementCommonSettings.validate_channels`
/// for a channel key that would collide with the record class.
pub trait RecordAttributes: Send + Sync {
    /// `hasattr(DataRecord, key) or key in DataRecord.model_fields`.
    ///
    /// # Errors
    ///
    /// What `hasattr` lets through: the exception of a class property other than
    /// `AttributeError` (`RuntimeError("Config access before init.")` of `config`).
    fn record_attribute(&self, key: &str) -> Result<bool, PyErrorValue>;
}

// WAITING (eos-server): `server/server.py` is ported there, `socket` with it.
/// The name lookup of `server/server.py:validate_ip_or_hostname`.
pub trait HostResolver: Send + Sync {
    /// `socket.gethostbyname(name)`; `None` where it returns `None`.
    ///
    /// # Errors
    ///
    /// The exception of the lookup (`socket.gaierror` of an unknown name).
    fn gethostbyname(&self, name: &str) -> Result<Option<String>, PyErrorValue>;
}

// WAITING (eos-adapter): the adapters of `adapter/adapter.py` and their `provider_id()`
// are ported there.
/// `adapter/adapter.py:adapter_providers()`, which the adapter settings ask for its ids.
pub trait AdapterProviderIds: Send + Sync {
    /// `[provider.provider_id() for provider in adapter_providers()]`.
    fn adapter_provider_ids(&self) -> Vec<String>;
}

// WAITING (eos-adapter): `get_adapter()`, `documentation_mode()` and the Home Assistant
// adapter of `adapter/homeassistant.py` are ported there.
/// The runtime state the computed fields of
/// `adapter/homeassistant.py:HomeAssistantAdapterCommonSettings` show, each the whole
/// property: `[]` in documentation mode and where the adapter or its call raises.
pub trait HomeAssistantRuntime: Send + Sync {
    /// `homeassistant_entity_ids`: the entity ids of the Home Assistant instance.
    ///
    /// # Errors
    ///
    /// The `TypeError` of a `HomeAssistant` provider that is no `HomeAssistantAdapter`.
    fn homeassistant_entity_ids(&self) -> Result<Vec<String>, PyErrorValue>;
    /// `eos_solution_entity_ids`: `sensor.eos_` and each optimization solution key.
    ///
    /// # Errors
    ///
    /// As [`Self::homeassistant_entity_ids`].
    fn eos_solution_entity_ids(&self) -> Result<Vec<String>, PyErrorValue>;
    /// `eos_device_instruction_entity_ids`: `sensor.eos_` and each resource of the plan.
    ///
    /// # Errors
    ///
    /// As [`Self::homeassistant_entity_ids`].
    fn eos_device_instruction_entity_ids(&self) -> Result<Vec<String>, PyErrorValue>;
}

/// The sources of every seam, for [`crate::Classes::new`].
#[derive(Clone)]
pub struct Seams {
    /// See [`PredictionProviderIds`].
    pub prediction_provider_ids: Arc<dyn PredictionProviderIds>,
    /// See [`RecordAttributes`].
    pub record_attributes: Arc<dyn RecordAttributes>,
    /// See [`HostResolver`].
    pub host_resolver: Arc<dyn HostResolver>,
    /// See [`AdapterProviderIds`].
    pub adapter_provider_ids: Arc<dyn AdapterProviderIds>,
    /// See [`HomeAssistantRuntime`].
    pub homeassistant: Arc<dyn HomeAssistantRuntime>,
}
