//! System services for config/config.py, with the installed provider IDs and profiles.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eos_commonsettings::runtime::{self, FixedEnvironment, Runtime};
use eos_devsettings::profile::{
    BatteryProfile, BatteryProfileStore, CurveFactory, InverterProfile, InverterProfileStore,
    ProfileError,
};
use eos_devsettings::profileadapter::{EosProfileStore, PrecomputedCurveFactory};
use eos_profile::profilestore::ProfileStore;
use eos_providersettings::seams::{
    AdapterProviderIds, HomeAssistantRuntime, HostResolver, PredictionProviderIds, ProviderKind,
    Seams,
};
use eos_pydantic::value::{Dict, PyErrorValue};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

use crate::classes::Sections;
use crate::config::{ConfigEos, Host, Inputs};
use crate::error::{Error, os_error, raised};

impl ConfigEos {
    /// Discover and load the configuration with live system services. The environment
    /// and CLI are the snapshots provided in inputs. Use Sections::live and Self::new
    /// to attach an adapter or override services before validation.
    ///
    /// # Errors
    ///
    /// The same startup and validation failures as Self::new.
    pub fn live(inputs: Inputs, init: &Dict) -> Result<Self, Error> {
        let sections = Sections::live(&inputs);
        let mut runtime = Runtime::system();
        runtime.environment = Arc::new(FixedEnvironment(
            inputs
                .environ
                .iter()
                .map(|(k, v)| (k.clone(), v.into()))
                .collect(),
        ));
        Self::new(inputs, sections, Arc::new(SystemHost), runtime, init)
    }
}

impl Sections {
    /// The normal EOS section classes, profile store and provider services. The
    /// Home Assistant entity lists are empty until an adapter is attached.
    #[must_use]
    pub fn live(inputs: &Inputs) -> Self {
        let profiles = Arc::new(Profiles {
            cwd: inputs.cwd.clone(),
            package_root: inputs.package_root.clone().into(),
            default_folder: inputs.user_data_dir.clone().into(),
            active: Mutex::new(None),
        });
        Self {
            cache: crate::waiting::cache_common_settings(),
            database: crate::waiting::database_common_settings(),
            thermal: crate::waiting::thermal_common_settings(),
            battery_profiles: profiles.clone(),
            inverter_profiles: profiles,
            heat_source_warnings: Arc::new(|message| {
                eos_log::warning!("devices.settings.heatsourcesettings", "{message}")
            }),
            providers: Seams {
                prediction_provider_ids: Arc::new(ProviderIds),
                record_attributes: Arc::new(eos_data::settings::DataRecordAttributes),
                host_resolver: Arc::new(Resolver),
                adapter_provider_ids: Arc::new(ProviderIds),
                homeassistant: Arc::new(NoHomeAssistant),
            },
        }
    }
}

/// The system clock and private temporary directories for ConfigEos::new.
pub struct SystemHost;

fn formatted(value: Input, format: Input) -> Option<String> {
    match to_datetime(&value, &format, &Input::None, false, false) {
        Ok(Formatted::Text(text)) => Some(text),
        _ => None,
    }
}

impl Host for SystemHost {
    fn timestamp(&self) -> String {
        formatted(Input::None, Input::Str("YYYYMMDDHHmmss".into()))
            .unwrap_or_else(|| eos_time::context::now_us().to_string())
    }
    fn storage_time(&self, mtime: f64) -> String {
        formatted(Input::Float(mtime), Input::Bool(true)).unwrap_or_else(|| mtime.to_string())
    }
    fn mkdtemp(&self) -> Result<String, Error> {
        use std::os::unix::fs::DirBuilderExt;
        let path = std::env::temp_dir().join(format!("eos-{}", eos_coremodel::pydantic::uuid4()));
        let name = path
            .to_str()
            .ok_or_else(|| raised("UnicodeError", "Temporary path is not UTF-8"))?;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| os_error(&e, name))?;
        Ok(name.to_owned())
    }
}

/// Refresh the compiled profile cache when general.data_folder_path changes.
struct Profiles {
    cwd: PathBuf,
    package_root: PathBuf,
    default_folder: PathBuf,
    active: Mutex<Option<(PathBuf, Arc<EosProfileStore>)>>,
}

impl Profiles {
    fn store(&self) -> Arc<EosProfileStore> {
        let folder = runtime::current()
            .config
            .as_ref()
            .and_then(|config| config.data_folder_path())
            .unwrap_or_else(|| self.default_folder.clone());
        let folder = self.cwd.join(folder);
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((current, store)) = &*active
            && *current == folder
        {
            return Arc::clone(store);
        }
        let store = Arc::new(EosProfileStore::new(Arc::new(ProfileStore::new(
            &folder,
            &self.package_root,
        ))));
        *active = Some((folder, Arc::clone(&store)));
        store
    }
}
impl BatteryProfileStore for Profiles {
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        BatteryProfileStore::get(self.store().as_ref(), name)
    }
}
impl InverterProfileStore for Profiles {
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError> {
        InverterProfileStore::get(self.store().as_ref(), name)
    }
    fn curves(&self) -> &dyn CurveFactory {
        &PrecomputedCurveFactory
    }
}

struct Resolver;
impl HostResolver for Resolver {
    fn gethostbyname(&self, name: &str) -> Result<Option<String>, PyErrorValue> {
        runtime::current().hosts.gethostbyname(name).map(Some)
    }
}

/// The order of prediction.py:PredictionProviderType and adapter.py:adapter_providers.
struct ProviderIds;

impl PredictionProviderIds for ProviderIds {
    fn prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String> {
        let ids: &[&str] = match kind {
            ProviderKind::ElecPrice => &[
                "ElecPriceAkkudoktor",
                "ElecPriceEnergyCharts",
                "ElecPriceFixed",
                "ElecPriceImport",
                "ElecPriceResidualLoad",
                "ElecPriceSMARD",
                "ElecPriceTibber",
            ],
            ProviderKind::ElecFee => &["ElecFeeFixed", "ElecFeeImport"],
            ProviderKind::FeedInTariff => &[
                "FeedInTariffAkkudoktor",
                "FeedInTariffDvhubOnline",
                "FeedInTariffEnergyCharts",
                "FeedInTariffFixed",
                "FeedInTariffImport",
                "FeedInTariffSMARD",
                "FeedInTariffTibber",
            ],
            ProviderKind::Load => &[
                "LoadAkkudoktor",
                "LoadAkkudoktorAdjusted",
                "LoadImport",
                "LoadVrm",
            ],
            ProviderKind::Weather => &["BrightSky", "ClearOutside", "WeatherImport", "OpenMeteo"],
            ProviderKind::PVForecast => &[
                "PVForecastAkkudoktor",
                "PVForecastAdaptiveAkkudoktor",
                "PVForecastForecastSolar",
                "PVForecastHomeAssistant",
                "PVForecastImport",
                "PVForecastPVLib",
                "PVForecastPVNode",
                "PVForecastSolcast",
                "PVForecastVrm",
            ],
        };
        ids.iter().map(|id| (*id).to_owned()).collect()
    }
}

impl AdapterProviderIds for ProviderIds {
    fn adapter_provider_ids(&self) -> Vec<String> {
        vec!["HomeAssistant".to_owned(), "NodeRED".to_owned()]
    }
}

/// No Home Assistant.
struct NoHomeAssistant;

impl HomeAssistantRuntime for NoHomeAssistant {
    fn homeassistant_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }

    fn eos_solution_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }

    fn eos_device_instruction_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }
}
