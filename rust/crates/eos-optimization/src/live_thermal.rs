//! Settings, history and parameter builder of `optimization/request/thermal.py`.
use crate::live::{LiveMeasurements, integer, section};
use crate::solutionmodel::instantiate;
use crate::task::ComfortBand;
use crate::thermal::{Estimate, HeatSource, Pump, ThermalData, ThermalInput, Zone};
use crate::{Error, Result};
use eos_config::config::ConfigEos;
use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::pydantic::{model_dump, uuid4};
use eos_devsettings::common::{field, float_of, instance};
use eos_heatpump::heatpump::{FromInstance, PackageFolder, Validated, get_heat_pump_preset};
use eos_models::thermal::ThermalParams;
use eos_numeric::NdArray;
use eos_pydantic::value::{ModelInstance, Value};
use eos_thermal::planninginput::{PerSlot, PlanningOptions, build_thermal_device};
use eos_thermal::presencehistory::{
    PresenceDiagnostics, PresenceHistory, PresenceHistoryInputs, PresenceSettings, ZoneRequest,
};
use eos_thermal::quality::MeasurementSample;
use eos_thermal::thermalabsences::StoreIo;
use eos_thermal::thermalcomfort::reported_absence_band;
use eos_thermal::thermaldistribution::Distribution;
use eos_thermal::thermalmodels::{RoomModel, thermal_comfort_band};
use eos_time::datetime::DateTime;
use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

impl From<eos_thermal::Error> for Error {
    fn from(error: eos_thermal::Error) -> Self {
        Self::of(&error)
    }
}
fn number(m: &ModelInstance, key: &str) -> Result<f64> {
    float_of(field(m, key)).ok_or_else(|| Error::value(format!("Invalid {key}.")))
}
fn text(m: &ModelInstance, key: &str) -> Option<String> {
    field(m, key).as_str_like().map(str::to_owned)
}
fn flag(m: &ModelInstance, key: &str) -> bool {
    matches!(field(m, key), Value::Bool(true))
}
fn band(v: &Value) -> Result<ComfortBand> {
    let m = instance(v).ok_or_else(|| Error::value("Missing thermal comfort band."))?;
    Ok(ComfortBand {
        min_temperature_c: number(m, "min_temperature_c")?,
        target_temperature_c: number(m, "target_temperature_c")?,
        max_temperature_c: number(m, "max_temperature_c")?,
    })
}
fn band_model(b: ComfortBand) -> Result<Value> {
    instantiate(
        thermal_comfort_band(),
        vec![
            ("min_temperature_c", Value::Float(b.min_temperature_c)),
            ("target_temperature_c", Value::Float(b.target_temperature_c)),
            ("max_temperature_c", Value::Float(b.max_temperature_c)),
        ],
    )
}

/// Apply the configured absence minimum and away comfort band.
///
/// # Errors
/// Invalid thermal comfort settings.
pub fn absence_band(occupied: ComfortBand, zone: &Zone) -> Result<ComfortBand> {
    let away = zone.unoccupied.map(band_model).transpose()?;
    band(&reported_absence_band(
        &band_model(occupied)?,
        away.as_ref(),
        &zone.minimum.map_or(Value::None, Value::Float),
    )?)
}

// The settings and performance crates use different model classes. Transfer only
// validated fields and revalidate nested points on the performance class.
fn performance<T: FromInstance>(value: &Value) -> Result<T> {
    Validated::<T>::validate(&model_dump(value, &Default::default())?)
        .map(Validated::into_value)
        .map_err(|e| Error::of(&e))
}
fn pump(m: &ModelInstance, files: &PackageFolder) -> Result<Pump> {
    let profile = match field(m, "custom_profile") {
        Value::None => get_heat_pump_preset(files, &field(m, "preset").str())
            .map_err(|e| Error::of(&e))?
            .into_value(),
        v => performance(v)?,
    };
    Ok(Pump {
        profile,
        electrical: performance(field(m, "electrical"))?,
        defrost: Some(performance(field(m, "defrost"))?),
        curve: match field(m, "heating_curve") {
            Value::None => None,
            v => Some(performance(v)?),
        },
        delivery_c: float_of(field(m, "delivery_temperature_c")),
        source_c: float_of(field(m, "source_temperature_c")),
        source_key: text(m, "source_temperature_measurement_key"),
    })
}
// Shared with workload estimates. Reading these fields never loads a
// performance map or touches the measurements.
struct SourceFacts {
    id: String,
    enabled: bool,
    kind: String,
    zones: Vec<String>,
}

impl SourceFacts {
    fn read(m: &ModelInstance) -> Self {
        Self {
            id: field(m, "device_id").str(),
            enabled: flag(m, "enabled"),
            kind: field(m, "kind").str(),
            zones: match field(m, "zone_ids") {
                Value::List(items) => items.iter().map(Value::str).collect(),
                _ => vec![],
            },
        }
    }
}

fn presence_enabled(settings: &ModelInstance) -> bool {
    field(settings, "provider").as_str_like() == Some("PresenceHistory")
}

fn presence_area(zone: &ModelInstance, enabled: bool) -> Option<String> {
    enabled.then(|| text(zone, "presence_area_id")).flatten()
}

pub(crate) fn preview_sources(config: &ConfigEos, devices: &ModelInstance) -> Vec<(String, bool)> {
    let Value::Dict(sources) = field(devices, "heat_sources") else {
        return vec![];
    };
    let Ok(thermal) = section(config, "thermal") else {
        return vec![];
    };
    let Value::Dict(zones) = field(thermal, "zones") else {
        return vec![];
    };
    let presence = section(config, "presence").is_ok_and(presence_enabled);
    sources
        .iter()
        .filter_map(|(_, item)| {
            let source = SourceFacts::read(instance(item)?);
            if !source.enabled || source.kind != "heat_pump" {
                return None;
            }
            let (_, zone) = crate::thermal::assigned_zone(&source.id, &source.zones, |key| {
                zones
                    .get(&Value::from(key))
                    .and_then(instance)
                    .filter(|zone| flag(zone, "enabled"))
            })
            .ok()?;
            Some((source.id, presence_area(zone, presence).is_some()))
        })
        .collect()
}

impl HeatSource {
    /// Read a validated source, retaining per-pump errors for the solution warnings.
    ///
    /// # Errors
    /// Malformed source settings.
    pub fn from_settings(m: &ModelInstance, files: &PackageFolder) -> Result<Self> {
        let facts = SourceFacts::read(m);
        Ok(Self {
            id: facts.id,
            enabled: facts.enabled,
            kind: facts.kind,
            zones: facts.zones,
            pump: instance(field(m, "heat_pump")).map(|hp| pump(hp, files)),
            min_power_w: number(m, "min_electric_power_w")?,
            max_power_w: float_of(field(m, "max_electric_power_w")),
            power_key: text(m, "electric_power_measurement_key"),
            heat_key: text(m, "thermal_power_measurement_key"),
            idle_threshold_w: float_of(field(m, "thermal_power_idle_electric_threshold_w")),
            idle_tolerance_w: number(m, "idle_power_tolerance_w")?,
            prices: [
                number(m, "shortfall_price_first_eur_per_kh")?,
                number(m, "shortfall_price_second_eur_per_kh")?,
                number(m, "comfort_penalty_eur_per_kh")?,
            ],
            protection_price: number(m, "protection_penalty_eur_per_kh")?,
        })
    }
}
impl Zone {
    /// Read the thermal zone and its measurement bindings.
    ///
    /// # Errors
    /// Invalid building, distribution or comfort parameters.
    pub fn from_settings(m: &ModelInstance, presence: bool) -> Result<Self> {
        let optional_band = |name| match field(m, name) {
            Value::None => Ok(None),
            v => band(v).map(Some),
        };
        Ok(Self {
            enabled: flag(m, "enabled"),
            model: match field(m, "model_parameters") {
                Value::None => None,
                v => Some(RoomModel::from_instance(v)?),
            },
            distribution: match field(m, "distribution") {
                Value::None => Distribution::Direct,
                v => Distribution::from_instance(v)?,
            },
            comfort: optional_band("comfort")?,
            unoccupied: optional_band("unoccupied_comfort")?,
            minimum: float_of(field(m, "absence_minimum_temperature_c")),
            warm_coasting: flag(m, "allow_warm_coasting"),
            target_key: text(m, "target_measurement_key"),
            target_age: integer(m, "target_max_age_seconds")?,
            room_key: text(m, "room_temperature_measurement_key"),
            outdoor_key: text(m, "outdoor_temperature_measurement_key"),
            air_key: instance(field(m, "distribution_measurements"))
                .and_then(|b| text(b, "air_temperature_measurement_key")),
            history_hours: integer(m, "state_history_hours")?,
            minimum_hours: integer(m, "minimum_state_history_hours")?,
            observation_window: float_of(field(m, "state_room_observation_window_seconds")),
            presence_area: presence_area(m, presence),
        })
    }
}

/// All thermal settings for one request.
pub struct ThermalSettings {
    /// Heat sources, in configuration order.
    pub sources: Vec<HeatSource>,
    /// Zone settings by identifier.
    pub zones: BTreeMap<String, Zone>,
    /// Thermal measurement freshness limit in seconds.
    pub age: i64,
    /// Whether to allow setback on provisional presence history.
    pub allow_provisional: bool,
}
impl ThermalSettings {
    /// Read validated settings and packaged performance maps.
    ///
    /// # Errors
    /// Invalid settings or unavailable sections.
    pub fn from_config(config: &ConfigEos, package_root: &Path) -> Result<Self> {
        let thermal = section(config, "thermal")?;
        let presence = section(config, "presence")?;
        let enabled = presence_enabled(presence);
        let files = PackageFolder::new(
            Fs::new(config.cwd()),
            PyPath::new(package_root.as_os_str().as_bytes()),
        );
        let mut sources = vec![];
        if let Value::Dict(items) = field(section(config, "devices")?, "heat_sources") {
            for (_, v) in items.iter() {
                let source = instance(v).ok_or_else(|| Error::value("Invalid heat source."))?;
                sources.push(HeatSource::from_settings(source, &files)?);
            }
        }
        let mut zones = BTreeMap::new();
        if let Value::Dict(items) = field(thermal, "zones") {
            for (key, v) in items.iter() {
                let zone = instance(v).ok_or_else(|| Error::value("Invalid thermal zone."))?;
                zones.insert(key.str(), Zone::from_settings(zone, enabled)?);
            }
        }
        Ok(Self {
            sources,
            zones,
            age: integer(thermal, "measurement_max_age_seconds")?,
            allow_provisional: flag(presence, "allow_provisional_setback"),
        })
    }
}

/// Call `thermal/planninginput.py:build_thermal_device` with the resolved slot inputs.
///
/// # Errors
/// Invalid thermal dynamics, map or slot inputs.
pub fn build(input: &ThermalInput<'_>) -> Result<ThermalParams> {
    let bands = input
        .bands
        .iter()
        .copied()
        .map(band_model)
        .collect::<Result<Vec<_>>>()?;
    let weights = input
        .weights
        .as_ref()
        .map(|rows| {
            NdArray::from_vec(&[rows.len(), 3], rows.as_flattened().to_vec())
                .map_err(|_| Error::value("Invalid comfort weight shape."))
        })
        .transpose()?;
    let source = input.source_c.map(|v| vec![v; input.outdoor.len()]);
    let options = PlanningOptions {
        comfort_shortfall_c: input.shortfall,
        slot_seconds: input.grid.interval_seconds as f64,
        first_slot_fraction: input.grid.first_slot_fraction()?,
        electrical: input.pump.electrical.clone(),
        initial_running: input.running,
        blocked: input.blocked.as_deref(),
        source_temperature_c: source.as_deref(),
        relative_humidity: input.humidity.as_deref(),
        defrost: input.pump.defrost.clone().unwrap_or_default(),
        protection_min_c: Some(PerSlot::Series(&input.protection)),
        reference_room_c: input.reference.as_deref().map(PerSlot::Series),
        max_electric_power_w: input.source.max_power_w,
        under_weight: weights.as_ref(),
        name: &input.source.id,
        ..Default::default()
    };
    let model = input
        .zone
        .model
        .as_ref()
        .ok_or_else(|| Error::value("Missing thermal model."))?;
    Ok(build_thermal_device(
        model,
        &input.zone.distribution,
        &input.pump.profile,
        &input.outdoor,
        &bands,
        &input.initial,
        Some(PerSlot::Series(&input.delivery)),
        &options,
    )?)
}

/// History and settings bound to the current planning observation.
pub struct LiveThermal<'a, 'b> {
    /// Current validated configuration.
    pub config: &'a ConfigEos,
    /// Measurement store shared with the electric devices.
    pub measurements: &'a LiveMeasurements<'b>,
    /// Presence history shared with the provider and absence service.
    pub history: &'a Mutex<PresenceHistory>,
    /// Registry for diagnostics from the persistent absence store.
    pub cache: &'a Arc<eos_cache::coreabc::Registry>,
    /// Slot origin of the run.
    pub start: &'a DateTime,
    /// Additional absences of this request only.
    pub absences: &'a [Value],
}

fn store_io(cache: Arc<eos_cache::coreabc::Registry>) -> StoreIo {
    StoreIo {
        uuid4: Box::new(|| {
            let hex = uuid4().replace('-', "");
            u128::from_str_radix(&hex, 16)
                .unwrap_or_default()
                .to_be_bytes()
        }),
        log_error: Box::new(move |message| cache.log(eos_cache::log::Level::Error, message)),
    }
}

impl ThermalData for LiveThermal<'_, '_> {
    fn samples(
        &self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> Result<Vec<MeasurementSample>> {
        Ok(self
            .measurements
            .store
            .borrow_mut()
            .get_samples(key, start, end, 100_000)?)
    }
    fn absence_band(&self, occupied: ComfortBand, zone: &Zone) -> Result<ComfortBand> {
        absence_band(occupied, zone)
    }
    fn build(&self, input: &ThermalInput<'_>) -> Result<ThermalParams> {
        build(input)
    }
    fn presence(
        &self,
        area: &str,
        starts: &[DateTime],
        first_end: &DateTime,
    ) -> Result<Vec<Estimate>> {
        self.presence_with_diagnostics(area, starts, first_end)
            .map(|(rows, _)| rows)
    }
    fn presence_with_diagnostics(
        &self,
        area: &str,
        starts: &[DateTime],
        first_end: &DateTime,
    ) -> Result<(Vec<Estimate>, Option<PresenceDiagnostics>)> {
        let presence = section(self.config, "presence")?;
        let thermal = section(self.config, "thermal")?;
        let mut data = model_dump(
            self.config
                .section("presence")
                .ok_or_else(|| Error::value("Missing presence settings."))?,
            &Default::default(),
        )?;
        let Value::Dict(items) = &mut data else {
            return Err(Error::value("Invalid presence settings."));
        };
        let delay = integer(presence, "absence_delay_seconds")?
            .max(integer(thermal, "absence_delay_seconds")?);
        let age = integer(presence, "sample_max_age_seconds")?
            .min(integer(thermal, "presence_max_age_seconds")?);
        items.insert(Value::from("absence_delay_seconds"), Value::from(delay));
        items.insert(Value::from("sample_max_age_seconds"), Value::from(age));
        let settings = PresenceSettings::validate(&data)?;
        let now = self.measurements.observation;
        let samples = eos_data::presence::PresenceReader {
            store: &self.measurements.store,
            error: &|e| {
                let error = Error::from(e);
                eos_thermal::Error::Other {
                    class: error.class,
                    message: error.message,
                }
            },
        };
        let general = section(self.config, "general")?;
        let zone = eos_config::general::timezone(general).map_err(|e| Error::value(e.message))?;
        let inputs = PresenceHistoryInputs {
            settings: &settings,
            timezone: zone.as_str_like(),
            ems_start_datetime: self.start,
            hours: float_of(field(section(self.config, "prediction")?, "hours")),
            get_samples: &samples,
            fs: &Fs::new(self.config.cwd()),
            data_folder: &PyPath::new(field(general, "data_folder_path").str()),
            store_io: &|| store_io(Arc::clone(self.cache)),
        };
        let request = ZoneRequest {
            zone: area,
            now,
            starts,
            first_interval_end: Some(first_end),
            publish: false,
            absences: self.absences,
        };
        let (estimates, diagnostics) = self
            .history
            .try_lock()
            .map_err(|_| Error::value("Presence history is busy."))?
            .forecast_zone_with_diagnostics(&inputs, &request, &mut |_, _| Ok(()))?;
        let rows = estimates
            .iter()
            .map(|v| {
                let row = instance(v).ok_or_else(|| Error::value("Invalid presence estimate."))?;
                Ok(Estimate {
                    source: field(row, "source").str(),
                    probability: float_of(field(row, "probability")),
                    provisional: flag(row, "history_is_provisional"),
                })
            })
            .collect::<Result<_>>()?;
        Ok((rows, Some(diagnostics)))
    }
}
