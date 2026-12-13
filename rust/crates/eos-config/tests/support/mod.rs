//! The stand-ins of the seams for the replays: the provider ids of the reference, no Home
//! Assistant, the packaged device profiles, a fixed clock.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eos_commonsettings::runtime::{FixedEnvironment, Runtime};
use eos_config::classes::Sections;
use eos_config::config::{ConfigEos, Host, Inputs};
use eos_config::error::Error;
use eos_providersettings::seams::{
    AdapterProviderIds, HomeAssistantRuntime, HostResolver, PredictionProviderIds, ProviderKind,
    RecordAttributes, Seams,
};
use eos_pydantic::value::{Dict, PyErrorValue, Value};

/// `__version__` of the reference.
pub const VERSION: &str = "0.4.0rc7.dev2612111285354784";

/// The fixed stamp of the recording's clock.
pub const STAMP: &str = "20260916082030";

/// `src/akkudoktoreos` of this checkout.
#[must_use]
pub fn package_root() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos");
    std::fs::canonicalize(&root)
        .unwrap_or(root)
        .to_string_lossy()
        .into_owned()
}

/// The provider ids of the reference.
pub struct ReferenceIds;

impl PredictionProviderIds for ReferenceIds {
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

/// No measurement key names an attribute of a record.
pub struct NoAttributes;

impl RecordAttributes for NoAttributes {
    fn record_attribute(&self, _key: &str) -> Result<bool, PyErrorValue> {
        Ok(false)
    }
}

/// `localhost` is `127.0.0.1`, no other name is known.
pub struct Localhost;

impl HostResolver for Localhost {
    fn gethostbyname(&self, name: &str) -> Result<Option<String>, PyErrorValue> {
        if name.eq_ignore_ascii_case("localhost") {
            return Ok(Some("127.0.0.1".to_owned()));
        }
        Err(PyErrorValue {
            class: "gaierror".to_owned(),
            message: "[Errno -2] Name or service not known".to_owned(),
        })
    }
}

/// The adapters of the reference.
pub struct ReferenceAdapters;

impl AdapterProviderIds for ReferenceAdapters {
    fn adapter_provider_ids(&self) -> Vec<String> {
        vec!["HomeAssistant".to_owned(), "NodeRED".to_owned()]
    }
}

/// No Home Assistant.
pub struct NoHomeAssistant;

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

/// The sections of the configuration with the stand-ins of the packages not on the base,
/// the profiles of `data_folder` and of the package.
#[must_use]
pub fn sections(data_folder: &Path) -> Sections {
    let store = Arc::new(eos_profile::profilestore::ProfileStore::new(
        data_folder,
        package_root(),
    ));
    let profiles = Arc::new(eos_devsettings::profileadapter::EosProfileStore::new(store));
    Sections {
        cache: eos_config::waiting::cache_common_settings(),
        database: eos_config::waiting::database_common_settings(),
        thermal: eos_config::waiting::thermal_common_settings(),
        battery_profiles: profiles.clone(),
        inverter_profiles: profiles,
        heat_source_warnings: Arc::new(|_| {}),
        providers: Seams {
            prediction_provider_ids: Arc::new(ReferenceIds),
            record_attributes: Arc::new(NoAttributes),
            host_resolver: Arc::new(Localhost),
            adapter_provider_ids: Arc::new(ReferenceAdapters),
            homeassistant: Arc::new(NoHomeAssistant),
        },
    }
}

/// The clock of the recording.
pub struct FixedClock {
    /// `tempfile.mkdtemp()`.
    pub temporary: String,
}

impl Host for FixedClock {
    fn timestamp(&self) -> String {
        STAMP.to_owned()
    }

    fn storage_time(&self, mtime: f64) -> String {
        format!("mtime {}", Value::Float(mtime).repr())
    }

    fn mkdtemp(&self) -> Result<String, Error> {
        std::fs::create_dir_all(&self.temporary)
            .map_err(|e| eos_config::error::os_error(&e, &self.temporary))?;
        Ok(self.temporary.clone())
    }
}

/// A temporary folder, removed when dropped.
pub struct World {
    /// The folder, resolved.
    pub root: PathBuf,
    /// Its name.
    pub text: String,
}

impl World {
    /// A new empty folder.
    #[must_use]
    pub fn new(tag: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let made = std::env::temp_dir().join(format!(
            "eos-config-{tag}-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&made).expect("a temporary folder");
        let root = std::fs::canonicalize(&made).expect("its real path");
        let text = root.to_string_lossy().into_owned();
        Self { root, text }
    }

    /// `text` with `<root>` replaced by the folder.
    #[must_use]
    pub fn rooted_in(&self, text: &str) -> String {
        text.replace("<root>", &self.text)
    }

    /// `text` with the folder as `<root>` and the package as `<package>`.
    #[must_use]
    pub fn rooted_out(&self, text: &str) -> String {
        text.replace(&self.text, "<root>")
            .replace(&package_root(), "<package>")
    }

    /// The inputs of a configuration in this folder.
    #[must_use]
    pub fn inputs(&self, environ: Vec<(String, String)>, cli: Dict) -> Inputs {
        Inputs {
            environ,
            cwd: self.root.clone(),
            user_data_dir: format!("{}/userdata", self.text),
            user_config_dir: format!("{}/userconfig", self.text),
            version: VERSION.to_owned(),
            package_root: package_root(),
            cli,
        }
    }

    /// A configuration in this folder.
    ///
    /// # Errors
    ///
    /// What [`ConfigEos::new`] raises.
    pub fn config(
        &self,
        environ: Vec<(String, String)>,
        cli: Dict,
        init: &Dict,
    ) -> Result<ConfigEos, Error> {
        let mut runtime = Runtime::system();
        runtime.environment = Arc::new(FixedEnvironment(
            environ
                .iter()
                .map(|(k, v)| (k.clone(), std::ffi::OsString::from(v)))
                .collect(),
        ));
        ConfigEos::new(
            self.inputs(environ, cli),
            sections(&self.root),
            Arc::new(FixedClock {
                temporary: format!("{}/temporary", self.text),
            }),
            runtime,
            init,
        )
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
