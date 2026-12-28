//! The settings classes of `config/config.py`: `SettingsEOS` (every section optional, for
//! updates), `SettingsEOSDefaults` (every section with its defaults) and `ConfigEOS` (the
//! configuration), composed from the section classes of the other crates.
//!
//! The section classes and their services can be injected through Sections.

use std::collections::BTreeSet;
use std::sync::Arc;

use eos_commonsettings::runtime::{self, SettingsConfig as InUse};
use eos_devsettings::heatsourcesettings::WarningSink;
use eos_devsettings::profile::{BatteryProfileStore, InverterProfileStore};
use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{ModelInstance, PyErrorValue, Value, py_eq};
use eos_settings::config::{SettingsConfig, base_settings_model_config};
use eos_settings::settings::SettingsClass;

use crate::base::{attr, extra};
use crate::devices::{DeviceClasses, devices_common_settings};
use crate::general::{Context, GeneralOf, Reference, ZONE_FIELDS, general_settings};

/// The section classes this crate does not declare itself, and the services the device
/// and provider classes read.
#[derive(Clone)]
pub struct Sections {
    /// `CacheCommonSettings`, see [`crate::waiting::cache_common_settings`].
    pub cache: Arc<ModelClass>,
    /// `DatabaseCommonSettings`, see [`crate::waiting::database_common_settings`].
    pub database: Arc<ModelClass>,
    /// `ThermalCommonSettings`, see [`crate::waiting::thermal_common_settings`].
    pub thermal: Arc<ModelClass>,
    /// The battery profiles (`get_profile_store()`).
    pub battery_profiles: Arc<dyn BatteryProfileStore>,
    /// The inverter profiles (`get_profile_store()`).
    pub inverter_profiles: Arc<dyn InverterProfileStore>,
    /// Where `HeatSourceSettings` logs its warnings.
    pub heat_source_warnings: WarningSink,
    /// What the provider settings read from the providers and adapters.
    pub providers: eos_providersettings::seams::Seams,
}

/// The names of the sections of `SettingsEOS`, in the order of its fields, with the
/// description of each (`config.py:407-473`).
pub const SECTIONS: [(&str, &str); 21] = [
    ("general", "General Settings"),
    ("cache", "Cache Settings"),
    ("database", "Database Settings"),
    ("ems", "Energy Management Settings"),
    ("logging", "Logging Settings"),
    ("devices", "Devices Settings"),
    (
        "thermal",
        "Optional thermal planning settings; disabled by default.",
    ),
    ("measurement", "Measurement Settings"),
    ("optimization", "Optimization Settings"),
    ("prediction", "Prediction Settings"),
    ("presence", "Optional learned presence prediction settings"),
    ("elecfee", "Electricity Fee Settings"),
    ("elecprice", "Electricity Price Settings"),
    ("feedintariff", "Feed In Tariff Settings"),
    ("load", "Load Settings"),
    ("pvforecast", "PV Forecast Settings"),
    ("weather", "Weather Settings"),
    ("server", "Server Settings"),
    ("utils", "Utilities Settings"),
    ("adapter", "Adapter Settings"),
    ("eosdash", "EOS-Dash Settings"),
];

/// The classes of one configuration.
#[derive(Clone)]
pub struct Classes {
    /// What the classes read from outside.
    pub context: Arc<Context>,
    /// `GeneralSettings`.
    pub general: Arc<ModelClass>,
    /// `DevicesCommonSettings`.
    pub devices: Arc<ModelClass>,
    /// `BatteriesCommonSettings` (of the batteries and the electric vehicles).
    pub battery: Arc<ModelClass>,
    /// The class of each section, in the order of [`SECTIONS`].
    pub sections: Vec<(String, Arc<ModelClass>)>,
    /// `SettingsEOS`.
    pub settings_eos: SettingsClass,
    /// `SettingsEOSDefaults`.
    pub settings_eos_defaults: Arc<ModelClass>,
    /// `ConfigEOS`, as a settings class (its sources are the configuration's).
    pub config_eos: SettingsClass,
    /// The provider settings classes.
    pub providers: Arc<eos_providersettings::Classes>,
}

impl Classes {
    /// The class of the section `name`.
    #[must_use]
    pub fn section(&self, name: &str) -> Option<&Arc<ModelClass>> {
        self.sections
            .iter()
            .find(|(section, _)| section == name)
            .map(|(_, class)| class)
    }
}

/// The settings config of `SettingsEOS` (`config.py:475-480`), which `ConfigEOS` inherits.
#[must_use]
pub fn settings_eos_config() -> SettingsConfig {
    SettingsConfig {
        env_nested_delimiter: Some("__".into()),
        nested_model_default_partial_update: true,
        env_prefix: "EOS_".into(),
        ..SettingsConfig::default()
    }
}

/// `value in collection` for the ids of a dict of devices (`collection or {}`).
fn ids_of(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Dict(items)) => items.iter().map(|(key, _)| key.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The text of a value of a set of str in `sorted(...)`, as Python prints a list of str.
fn sorted_list(items: &BTreeSet<String>) -> String {
    let texts: Vec<String> = items
        .iter()
        .map(|i| Value::from(i.as_str()).repr())
        .collect();
    format!("[{}]", texts.join(", "))
}

/// The members of a dict of models (`collection.values()`).
fn members(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Dict(items)) => items.iter().map(|(_, member)| member).collect(),
        _ => Vec::new(),
    }
}

/// Whether a presence zone names a presence channel of the measurements.
fn has_presence_channel(channels: Option<&Value>, binding: &Value) -> bool {
    let channel = match (channels, attr(binding, "measurement_key")) {
        (Some(Value::Dict(channels)), Some(key)) => channels.get(key),
        _ => None,
    };
    channel
        .and_then(|channel| attr(channel, "quantity"))
        .is_some_and(|quantity| quantity.as_str_like() == Some("presence"))
}

/// `SettingsEOSDefaults._missing_thermal_references()`: all references of the thermal
/// settings to members that do not exist.
fn missing_thermal_references(model: &ModelInstance) -> BTreeSet<Reference> {
    let none = Value::None;
    let section = |name: &str| model.get(name).unwrap_or(&none);
    let repr = |value: Option<&Value>| value.unwrap_or(&none).repr();
    let holds = |ids: &[Value], id: &Value| ids.iter().any(|known| py_eq(known, id));
    let thermal = section("thermal");
    let presence = section("presence");
    let zones = ids_of(attr(thermal, "zones"));
    let areas = ids_of(attr(presence, "zones"));
    let mut missing = BTreeSet::new();
    for device in members(attr(section("devices"), "heat_sources")) {
        if let Some(Value::List(ids) | Value::Tuple(ids)) = attr(device, "zone_ids") {
            for zone in ids.iter().filter(|id| !holds(&zones, id)) {
                missing.insert((
                    format!("heat source {}", repr(attr(device, "device_id"))),
                    format!("thermal zone {}", zone.repr()),
                ));
            }
        }
    }
    for zone in members(attr(thermal, "zones")) {
        if let Some(area) = attr(zone, "presence_area_id")
            && !matches!(area, Value::None)
            && !holds(&areas, area)
        {
            missing.insert((
                format!("thermal zone {}", repr(attr(zone, "zone_id"))),
                format!("presence area {}", area.repr()),
            ));
        }
    }
    if !matches!(attr(presence, "provider"), None | Some(Value::None))
        && let Some(Value::Dict(bindings)) = attr(presence, "zones")
    {
        let channels = attr(section("measurement"), "channels");
        for (key, binding) in bindings.iter() {
            if !has_presence_channel(channels, binding) {
                missing.insert((
                    format!("presence zone {}", key.repr()),
                    format!("channel {}", repr(attr(binding, "measurement_key"))),
                ));
            }
        }
    }
    missing
}

/// `SettingsEOS.validate_devices_at_site` (devices, wrap): device times without a zone are
/// read in the zone of the general settings given with them. A `partial` update may hold
/// only some of these or none: the ones it does not set are those of the configuration in
/// use.
fn validate_devices_at_site(partial: bool) -> FieldValidatorFn {
    FieldValidatorFn::Wrap(Arc::new(move |value, handler, info| {
        let mut general = info.data.as_ref().and_then(|data| {
            data.iter()
                .find(|(name, _)| name == "general")
                .map(|(_, general)| general.clone())
        });
        if partial
            && let Some(in_use) = runtime::current().config.as_ref().and_then(|c| c.general())
        {
            let given = match &general {
                Some(Value::Model(given)) => ZONE_FIELDS
                    .into_iter()
                    .filter(|name| given.fields_set.iter().any(|set| set == name))
                    .filter_map(|name| Some((name.to_owned(), given.get(name)?.clone())))
                    .collect(),
                _ => Vec::new(),
            };
            general = Some(eos_pydantic::model::model_copy(&in_use, Some(given), false));
        }
        let general = general
            .filter(|general| !matches!(general, Value::None))
            .map(|general| Arc::new(GeneralOf(general)) as Arc<dyn InUse>);
        runtime::validating_with(general, || handler.call(value))
    }))
}

/// `SettingsEOSDefaults.validate_thermal_references` (model, after). Its
/// `ThermalReferenceError` leaves the references in the context.
fn validate_thermal_references(context: &Context, model: &ModelInstance) -> Result<(), FnError> {
    check_thermal_references(model).map_err(|error| match error {
        FnError::Value(message) => {
            context.set_missing_references(missing_thermal_references(model));
            crate::base::raised(PyErrorValue {
                class: "ThermalReferenceError".to_owned(),
                message,
            })
        }
        other => other,
    })
}

fn check_thermal_references(model: &ModelInstance) -> Result<(), FnError> {
    let none = Value::None;
    let section = |name: &str| model.get(name).unwrap_or(&none);
    let devices = section("devices");
    let thermal = section("thermal");
    let heat_sources = attr(devices, "heat_sources")
        .cloned()
        .unwrap_or(Value::None);
    let known_zones: Vec<Value> = ids_of(attr(thermal, "zones"));
    let mut existing: Vec<Value> = Vec::new();
    for group in [
        "batteries",
        "electric_vehicles",
        "inverters",
        "home_appliances",
    ] {
        existing.extend(ids_of(attr(devices, group)));
    }
    let heat_ids = ids_of(Some(&heat_sources));
    if heat_ids
        .iter()
        .any(|id| existing.iter().any(|e| py_eq(e, id)))
    {
        return Err(FnError::Value(
            "Heat-source device IDs must be unique across device groups".into(),
        ));
    }
    let mut planned: Vec<(String, String)> = Vec::new();
    if let Value::Dict(sources) = &heat_sources {
        for (_, device) in sources.iter() {
            let device_id = attr(device, "device_id")
                .map(Value::str)
                .unwrap_or_default();
            let zone_ids: Vec<String> = match attr(device, "zone_ids") {
                Some(Value::List(ids) | Value::Tuple(ids)) => ids.iter().map(Value::str).collect(),
                _ => Vec::new(),
            };
            let unknown: BTreeSet<String> = zone_ids
                .iter()
                .filter(|id| {
                    !known_zones
                        .iter()
                        .any(|z| py_eq(z, &Value::from(id.as_str())))
                })
                .cloned()
                .collect();
            if !unknown.is_empty() {
                return Err(FnError::Value(format!(
                    "Heat source {} references unknown thermal zones: {}",
                    Value::from(device_id.as_str()).repr(),
                    sorted_list(&unknown)
                )));
            }
            let enabled = matches!(attr(device, "enabled"), Some(Value::Bool(true)));
            let heat_pump = attr(device, "kind").and_then(Value::as_str_like) == Some("heat_pump");
            if enabled && heat_pump {
                for zone_id in &zone_ids {
                    let first = match planned.iter().find(|(zone, _)| zone == zone_id) {
                        Some((_, first)) => first.clone(),
                        None => {
                            planned.push((zone_id.clone(), device_id.clone()));
                            device_id.clone()
                        }
                    };
                    if first != device_id {
                        return Err(FnError::Value(format!(
                            "Thermal zone {} is heated by two heat sources, {} and {}",
                            Value::from(zone_id.as_str()).repr(),
                            Value::from(first.as_str()).repr(),
                            Value::from(device_id.as_str()).repr()
                        )));
                    }
                }
            }
        }
    }
    let presence = section("presence");
    let presence_zones = ids_of(attr(presence, "zones"));
    if let Some(Value::Dict(zones)) = attr(thermal, "zones") {
        for (_, zone) in zones.iter() {
            if let Some(area) = attr(zone, "presence_area_id")
                && !matches!(area, Value::None)
                && !presence_zones.iter().any(|z| py_eq(z, area))
            {
                let zone_id = attr(zone, "zone_id").cloned().unwrap_or(Value::None);
                return Err(FnError::Value(format!(
                    "Thermal zone {} references an unknown presence area",
                    zone_id.repr()
                )));
            }
        }
    }
    if !matches!(attr(presence, "provider"), None | Some(Value::None)) {
        let channels = attr(section("measurement"), "channels");
        if let Some(Value::Dict(bindings)) = attr(presence, "zones") {
            for (_, binding) in bindings.iter() {
                if !has_presence_channel(channels, binding) {
                    return Err(FnError::Value(
                        "Presence providers require a typed EOS presence measurement channel"
                            .into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The classes of the configuration of `context`, with the sections of `sections`.
#[must_use]
pub fn classes(context: &Arc<Context>, sections: &Sections) -> Classes {
    let providers = Arc::new(eos_providersettings::Classes::new(&sections.providers));
    let provider = |name: &str| -> Arc<ModelClass> {
        match providers.model(name) {
            Some(class) => Arc::clone(class),
            // Every name below is a class of `eos-providersettings`.
            None => ModelBuilder::new(name).build(),
        }
    };
    let general = general_settings(context);
    let battery = eos_devsettings::batterysettings::batteries_common_settings(Arc::clone(
        &sections.battery_profiles,
    ));
    let inverter = eos_devsettings::invertersettings::inverter_common_settings(Arc::clone(
        &sections.inverter_profiles,
    ));
    let home_appliance = eos_devsettings::homeappliancesettings::home_appliance_common_settings();
    let heat_source = eos_devsettings::heatsourcesettings::heat_source_settings(Arc::clone(
        &sections.heat_source_warnings,
    ));
    let grid_connection = eos_devsettings::gridsettings::grid_connection_settings();
    let devices = devices_common_settings(&DeviceClasses {
        battery: &battery,
        inverter: &inverter,
        home_appliance: &home_appliance,
        heat_source: &heat_source,
        grid_connection: &grid_connection,
    });
    let section_classes: Vec<(String, Arc<ModelClass>)> = vec![
        ("general".into(), Arc::clone(&general)),
        ("cache".into(), Arc::clone(&sections.cache)),
        ("database".into(), Arc::clone(&sections.database)),
        (
            "ems".into(),
            Arc::clone(eos_commonsettings::emsettings::energy_management_common_settings()),
        ),
        (
            "logging".into(),
            Arc::clone(eos_commonsettings::logsettings::logging_common_settings()),
        ),
        ("devices".into(), Arc::clone(&devices)),
        ("thermal".into(), Arc::clone(&sections.thermal)),
        ("measurement".into(), provider("MeasurementCommonSettings")),
        (
            "optimization".into(),
            Arc::clone(eos_commonsettings::optimization::optimization_common_settings()),
        ),
        (
            "prediction".into(),
            eos_providersettings::prediction::prediction::native_settings(),
        ),
        ("presence".into(), provider("PresenceCommonSettings")),
        ("elecfee".into(), provider("ElecFeeCommonSettings")),
        ("elecprice".into(), provider("ElecPriceCommonSettings")),
        (
            "feedintariff".into(),
            provider("FeedInTariffCommonSettings"),
        ),
        ("load".into(), provider("LoadCommonSettings")),
        ("pvforecast".into(), provider("PVForecastCommonSettings")),
        ("weather".into(), provider("WeatherCommonSettings")),
        (
            "server".into(),
            Arc::clone(eos_commonsettings::server::server_common_settings()),
        ),
        (
            "utils".into(),
            Arc::clone(eos_commonsettings::utils::utils_common_settings()),
        ),
        ("adapter".into(), provider("AdapterCommonSettings")),
        (
            "eosdash".into(),
            eos_commonsettings::dashsettings::native_settings(),
        ),
    ];
    let mut settings_eos = ModelBuilder::new("SettingsEOS")
        .module("akkudoktoreos.config.config")
        .doc("Settings for all EOS.\n\nOnly used to update the configuration with specific settings.")
        .config(base_settings_model_config());
    for ((name, class), (_, description)) in section_classes.iter().zip(SECTIONS) {
        settings_eos = settings_eos.field(
            name,
            Type::optional(Type::Model(Arc::clone(class))),
            Field::default(Value::None).json_schema_extra(extra(description, None)),
        );
    }
    let settings_eos = settings_eos
        .field_validator(
            &["devices"],
            "validate_devices_at_site",
            validate_devices_at_site(true),
        )
        .build();
    let defaults_of = |name: &str, doc: &str, base: &Arc<ModelClass>| -> Arc<ModelClass> {
        let mut builder = ModelBuilder::new(name)
            .module("akkudoktoreos.config.config")
            .doc(doc)
            .config(base_settings_model_config())
            .subclass_of(base)
            // `__hash__` of `SettingsEOSDefaults` (`id(self)`) and of `ConfigEOS`
            // (`hash("config_eos")`): `eos-coremodel` hashes a model through a private
            // `_uuid`, one per instance like `id(self)`.
            .private_attr("_uuid", || Value::Str(eos_coremodel::pydantic::uuid4()));
        for (section, class) in &section_classes {
            builder = builder.field(
                section,
                Type::Model(Arc::clone(class)),
                eos_providersettings::base::factory_model(class),
            );
        }
        let context = Arc::clone(context);
        builder
            .field_validator(
                &["devices"],
                "validate_devices_at_site",
                validate_devices_at_site(false),
            )
            .model_validator(
                "validate_thermal_references",
                ModelValidatorFn::After(Arc::new(move |model, _| match model {
                    Value::Model(instance) => {
                        validate_thermal_references(&context, instance).map(|()| model.clone())
                    }
                    _ => Ok(model.clone()),
                })),
            )
            .build()
    };
    let settings_eos_defaults = defaults_of(
        "SettingsEOSDefaults",
        "Settings for all of EOS with defaults.\n\nUsed by ConfigEOS instance to make all fields \
         available.",
        &settings_eos,
    );
    let config_eos = defaults_of(
        "ConfigEOS",
        "Singleton configuration handler for the EOS application.",
        &settings_eos_defaults,
    );
    Classes {
        context: Arc::clone(context),
        general,
        devices,
        battery,
        sections: section_classes,
        settings_eos: SettingsClass {
            model: settings_eos,
            config: settings_eos_config(),
            customise: Some(eos_settings::eosconfig::settings_eos_customise()),
        },
        settings_eos_defaults,
        config_eos: SettingsClass {
            model: config_eos,
            config: settings_eos_config(),
            customise: None,
        },
        providers,
    }
}
