//! `devices/devices.py`: status reports between runs. Settings live in eos-devsettings.

use crate::{Error, Result};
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
}

use crate::requestdevices::{Appliance, Devices, Inverter, Storage};
use eos_devsettings::{
    batterysettings::{as_vehicle, batteries_common_settings},
    common::{after, before, model_before, settings_base, value_error},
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
    .field_validator(
        &["electric_vehicles"],
        "_default_vehicle_profile",
        after(|value| {
            // `DevicesCommonSettings._default_vehicle_profile`: a vehicle without an explicit
            // profile gets the one of an AC charger.
            let Value::Dict(vehicles) = value else {
                return Ok(value.clone());
            };
            let mut result = Dict::new();
            for (key, vehicle) in vehicles.iter() {
                let vehicle = match vehicle {
                    Value::Model(vehicle) => Value::Model(Box::new(as_vehicle(vehicle))),
                    other => other.clone(),
                };
                result.insert(key.clone(), vehicle);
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
