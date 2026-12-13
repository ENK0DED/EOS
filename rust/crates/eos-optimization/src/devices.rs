//! `devices/devices.py`: status reports between runs. Settings live in eos-devsettings.

use crate::{Error, Result};
use eos_coremodel::pydantic::pydantic_base_model;
use eos_devsettings::common::{field, instance, int_of};
use eos_emplan::emplan::plan::resource_status;
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::DateTime;
use std::collections::HashMap;

/// `ResourceKey`: an actuator ID of None and an empty ID are distinct.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct ResourceKey {
    /// ID of the resource.
    pub resource_id: String,
    /// Optional actuator.
    pub actuator_id: Option<String>,
}
impl ResourceKey {
    /// `ResourceKey.as_tuple`.
    #[must_use]
    pub fn as_tuple(&self) -> (&str, Option<&str>) {
        (&self.resource_id, self.actuator_id.as_deref())
    }
}

/// File operations needed by `ResourceRegistry.save/load`.
pub trait RegistryCache {
    /// Replace the file, truncating any previous content.
    ///
    /// # Errors
    /// The cache write failed.
    fn replace(&mut self, key: &str, text: &str) -> Result<()>;
    /// Read the cached JSON if present.
    ///
    /// # Errors
    /// The cache lookup failed.
    fn read(&self, key: &str) -> Result<Option<String>>;
}

const KEY: &str = "resource_registry";

/// `ResourceRegistry` owned by the EMS. The clock comes from the caller.
pub struct ResourceRegistry {
    /// Record history as well as the latest status.
    pub keep_history: bool,
    /// Python slice limit. Zero keeps all records.
    pub history_size: i64,
    latest: HashMap<ResourceKey, Value>,
    history: HashMap<ResourceKey, Vec<(DateTime, Value)>>,
}

impl Default for ResourceRegistry {
    fn default() -> Self {
        Self::new(false, 100)
    }
}
impl ResourceRegistry {
    /// Start with empty status maps.
    #[must_use]
    pub fn new(keep_history: bool, history_size: i64) -> Self {
        Self {
            keep_history,
            history_size,
            latest: HashMap::new(),
            history: HashMap::new(),
        }
    }

    /// `update_status`: remember a report with its transition time or the observation time.
    ///
    /// # Errors
    /// A report outside the ResourceStatus union.
    pub fn update_status(
        &mut self,
        key: ResourceKey,
        status: &Value,
        now: &DateTime,
    ) -> Result<()> {
        let status =
            TypeAdapter::new(&resource_status()).validate_python(status, Default::default())?;
        if self.keep_history {
            let time = instance(&status)
                .and_then(|s| as_datetime(field(s, "transition_timestamp")))
                .unwrap_or(now);
            let records = self.history.entry(key.clone()).or_default();
            if records.len() >= 1_000_000 {
                return Err(Error::undefined("resource history exceeds supported size"));
            }
            records.push((time.clone(), status.clone()));
            let remove = match self.history_size {
                0 => 0,
                n if n > 0 => records.len().saturating_sub(n as usize),
                n => (n.unsigned_abs() as usize).min(records.len()),
            };
            records.drain(..remove);
        }
        self.latest.insert(key, status);
        Ok(())
    }

    /// `status_latest`.
    #[must_use]
    pub fn status_latest(&self, key: &ResourceKey) -> Option<&Value> {
        self.latest.get(key)
    }
    /// `status_exists`.
    #[must_use]
    pub fn status_exists(&self, key: &ResourceKey) -> bool {
        self.latest.contains_key(key)
    }
    /// `status_history`.
    ///
    /// # Errors
    /// History tracking is disabled.
    pub fn status_history(&self, key: &ResourceKey) -> Result<&[(DateTime, Value)]> {
        if !self.keep_history {
            return Err(Error::new("RuntimeError", "History tracking is disabled."));
        }
        Ok(self.history.get(key).map_or(&[], Vec::as_slice))
    }

    /// `model_dump_json(indent=4)` of the reference.
    ///
    /// # Errors
    /// Python converts a ResourceKey to a dict, which cannot key a dict.
    pub fn dump(&self) -> Result<String> {
        if !self.latest.is_empty() || !self.history.is_empty() {
            return Err(Error::new("TypeError", "unhashable type: 'dict'"));
        }
        Ok(format!(
            "{{\n    \"keep_history\": {},\n    \"history_size\": {},\n    \"latest\": {{}},\n    \"history\": {{}}\n}}",
            self.keep_history, self.history_size
        ))
    }

    /// Write the registry to the resource registry cache file.
    ///
    /// # Errors
    /// Serialization or cache errors.
    pub fn save(&self, cache: &mut dyn RegistryCache) -> Result<()> {
        // CacheFileStore.create reuses an existing file or creates an empty one
        // before serialization. A failed dump leaves that file unchanged.
        if cache.read(KEY)?.is_none() {
            cache.replace(KEY, "")?;
        }
        cache.replace(KEY, &self.dump()?)
    }

    /// `load` leaves the previous registry unchanged on a malformed file.
    /// Returns the diagnostic for the caller to log.
    ///
    /// # Errors
    /// The cache lookup failed.
    pub fn load(&mut self, cache: &dyn RegistryCache) -> Result<Option<String>> {
        let Some(text) = cache.read(KEY)? else {
            return Ok(None);
        };
        match Self::decode(&text) {
            Ok(loaded) => {
                *self = loaded;
                Ok(None)
            }
            Err(e) => Ok(Some(format!("Can not load resource registry: {e}"))),
        }
    }

    fn decode(text: &str) -> Result<Self> {
        // JSON object keys are strings. None can validate as a ResourceKey.
        let empty = || Field::factory("dict", || Value::Dict(Dict::new()));
        let class = pydantic_base_model("ResourceRegistry")
            .field(
                "keep_history",
                Type::Bool,
                Field::default(Value::Bool(false)),
            )
            .field("history_size", Type::Int, Field::default(Value::from(100)))
            .field("latest", Type::bare_dict(), empty())
            .field("history", Type::bare_dict(), empty())
            .build();
        let data = eos_coremodel::pyjson::loads(text)?;
        let value = eos_pydantic::model::model_validate(&class, &data, None)?;
        let model = instance(&value).ok_or_else(|| Error::value("Expected registry"))?;
        for name in ["latest", "history"] {
            if !matches!(field(model,name),Value::Dict(d) if d.is_empty()) {
                return Err(Error::value("Invalid resource key"));
            }
        }
        Ok(Self::new(
            matches!(field(model, "keep_history"), Value::Bool(true)),
            int_of(field(model, "history_size")).ok_or_else(|| Error::undefined("history size"))?,
        ))
    }
}

use crate::requestdevices::{Appliance, Devices, Inverter, Storage};
use eos_devsettings::{
    batterysettings::batteries_common_settings,
    common::{before, model_before, settings_base, value_error},
    formersettings::move_former_import_limit,
    gridsettings::grid_connection_settings,
    heatsourcesettings::{WarningSink, heat_source_settings},
    homeappliancesettings::home_appliance_common_settings,
    invertersettings::inverter_common_settings,
    profile::{BatteryProfileStore, InverterProfileStore},
};
use eos_pydantic::{schema::ModelClass, value::ModelInstance};
use std::sync::Arc;

const GROUPS: [&str; 5] = [
    "batteries",
    "electric_vehicles",
    "inverters",
    "home_appliances",
    "heat_sources",
];

/// `DevicesCommonSettings` of devices.py. Each collection supplies the default
/// device ID from the map key, and preserves declaration order.
#[must_use]
pub fn devices_common_settings(
    batteries: Arc<dyn BatteryProfileStore>,
    inverters: Arc<dyn InverterProfileStore>,
    warnings: WarningSink,
) -> Arc<ModelClass> {
    let battery = batteries_common_settings(batteries);
    let classes = [
        battery.clone(),
        battery,
        inverter_common_settings(inverters),
        home_appliance_common_settings(),
        heat_source_settings(warnings),
    ];
    let mut m = settings_base("DevicesCommonSettings").module("akkudoktoreos.devices.devices");
    let empty = || Field::factory("dict", || Value::Dict(Dict::new()));
    for (i, (key, class)) in GROUPS.into_iter().zip(classes).enumerate() {
        let ty = Type::dict(Type::Str, Type::Model(class));
        m = if i < 3 {
            m.field(key, Type::optional(ty), Field::default(Value::None))
        } else {
            m.field(key, ty, empty())
        };
        if key != "heat_sources" {
            m = m.field(
                &format!("max_{key}"),
                Type::optional(Type::Int),
                Field::default(Value::None).ge(0),
            );
        }
    }
    m.field(
        "grid_connection",
        Type::Model(grid_connection_settings()),
        empty().validate_default(true),
    )
    .model_validator(
        "_move_former_import_limit",
        model_before(|v| {
            if let Value::Dict(d) = v
                && let Some(data) =
                    move_former_import_limit(d).map_err(|e| value_error(e.to_string()))?
            {
                return Ok(Value::Dict(data));
            }
            Ok(v.clone())
        }),
    )
    .field_validator(
        &GROUPS,
        "validate_device_ids",
        before(|v| {
            let Value::Dict(map) = v else {
                return Ok(v.clone());
            };
            let mut result = Dict::new();
            for (key, device) in map.iter() {
                let mut item = device.clone();
                let id = match &mut item {
                    Value::Dict(d) => {
                        if d.get_str("device_id").is_none() {
                            d.insert("device_id".into(), key.clone());
                        }
                        d.get_str("device_id")
                    }
                    Value::Model(m) => Some(field(m, "device_id")),
                    _ => None,
                };
                if let Some(id) = id
                    && !eos_pydantic::value::py_eq(id, key)
                {
                    return Err(value_error(format!(
                        "device_id {} must match map key {}",
                        id.repr(),
                        key.repr()
                    )));
                }
                result.insert(key.clone(), item);
            }
            Ok(Value::Dict(result))
        }),
    )
    .computed_field("measurement_keys", Type::list(Type::Str), None, |m| {
        let mut keys = vec![];
        for key in GROUPS.iter().take(4) {
            for device in group(m, key) {
                if let Ok(Value::List(mut items)) =
                    eos_coremodel::pydantic::getattr(device, "measurement_keys")
                {
                    keys.append(&mut items);
                }
            }
        }
        Value::List(keys)
    })
    .build()
}
fn group<'a>(model: &'a ModelInstance, key: &str) -> impl Iterator<Item = &'a ModelInstance> {
    let devices = match field(model, key) {
        Value::Dict(items) => Some(items),
        _ => None,
    };
    devices
        .into_iter()
        .flat_map(|d| d.iter())
        .filter_map(|(_, item)| instance(item))
}

impl<'a> Devices<'a> {
    /// Read the validated device groups. The caller supplies the corresponding
    /// appliance scheduling models, including any time windows and absolute dates.
    ///
    /// # Errors
    /// Invalid settings or missing appliance models.
    pub fn from_settings(
        m: &ModelInstance,
        batteries: Arc<dyn BatteryProfileStore>,
        inverters: Arc<dyn InverterProfileStore>,
        appliances: &[&'a dyn eos_appliance::appliancescheduling::ApplianceSettings],
    ) -> Result<Self> {
        let storage = |key| {
            group(m, key)
                .map(|d| Storage::new(d, batteries.clone()))
                .collect::<Result<Vec<_>>>()
        };
        let mut result = Self {
            batteries: storage("batteries")?,
            vehicles: storage("electric_vehicles")?,
            inverters: group(m, "inverters")
                .map(|d| Inverter::new(d, inverters.clone()))
                .collect(),
            ..Self::default()
        };
        for (key, maximum) in GROUPS.iter().zip(&mut result.maxima) {
            *maximum =
                int_of(field(m, &format!("max_{key}"))).and_then(|n| usize::try_from(n).ok());
        }
        for device in group(m, "home_appliances") {
            let id = field(device, "device_id").str();
            let settings = appliances
                .iter()
                .find(|a| a.device_id() == id)
                .ok_or_else(|| Error::value(format!("Missing appliance schedule for {id}")))?;
            let channel = |key| field(device, key).as_str_like().map(str::to_owned);
            result.appliances.push(Appliance {
                settings: *settings,
                run_started_key: channel("run_started_measurement_key"),
                completed_key: channel("cycles_completed_measurement_key"),
            });
        }
        Ok(result)
    }

    /// `DevicesCommonSettings.check_device_profiles` in configuration order.
    ///
    /// # Errors
    /// A profile store or resolution error.
    pub fn check_device_profiles(&self) -> Result<(Vec<String>, Vec<String>)> {
        let mut errors = vec![];
        let mut warnings = vec![];
        let mut append = |(e, w): (Vec<String>, Vec<String>)| {
            errors.extend(e);
            warnings.extend(w);
        };
        for s in self.batteries.iter().chain(&self.vehicles) {
            append(s.device.check_profile().map_err(|e| Error::of(&e))?);
        }
        for i in &self.inverters {
            append(i.device.check_profile().map_err(|e| Error::of(&e))?);
        }
        Ok((errors, warnings))
    }

    /// `DevicesCommonSettings.devices_using_profile` in configuration order.
    #[must_use]
    pub fn devices_using_profile(&self, kind: &str, name: &str) -> Vec<String> {
        self.batteries
            .iter()
            .chain(&self.vehicles)
            .filter(|s| s.device.uses_profile(kind, name))
            .map(|s| s.device.settings.device_id.clone())
            .chain(
                self.inverters
                    .iter()
                    .filter(|i| i.device.uses_profile(kind, name))
                    .map(|i| i.device.settings.device_id.clone()),
            )
            .collect()
    }
}

impl RegistryCache for &eos_cache::coreabc::Registry {
    fn replace(&mut self, key: &str, text: &str) -> Result<()> {
        use eos_cache::filestore::{CacheFileStore, CreateOptions};
        let store = CacheFileStore::new(self)?;
        let file = store.create(
            self,
            key,
            &CreateOptions {
                mode: "w+".into(),
                suffix: Some(".json".into()),
                ..Default::default()
            },
        )?;
        file.seek(0)?;
        file.write(&eos_cache::pyfile::Data::Text(text.to_owned()))?;
        file.truncate(None)?;
        file.flush()?;
        Ok(())
    }

    fn read(&self, key: &str) -> Result<Option<String>> {
        use eos_cache::filestore::CacheFileStore;
        let store = CacheFileStore::new(self)?;
        let Some(file) = store.get(self, key, &Default::default())? else {
            return Ok(None);
        };
        file.seek(0)?;
        match file.read()? {
            eos_cache::pyfile::Data::Text(text) => Ok(Some(text)),
            eos_cache::pyfile::Data::Bytes(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| Error::value(e.to_string())),
        }
    }
}
