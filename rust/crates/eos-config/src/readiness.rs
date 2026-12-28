//! `config/readiness.py`: what EOS still needs before it can predict and optimize.
//!
//! The checks are pure functions of the configuration as the server reports it
//! (`GET /v1/config`): nested dicts of JSON values with the computed fields. Each check
//! reports what is still to do in one area, one sentence per item. The configuration is
//! ready when no area has anything left to do. Hints do not count.

use std::collections::BTreeSet;

use eos_commonsettings::configabc::is_home_assistant_addon;
use eos_pydantic::schema::Default;
use eos_pydantic::serialize::{DumpOptions, model_dump_json_mode};
use eos_pydantic::value::{CompareOp, Dict, Value, py_eq, try_py_compare};

use crate::config::ConfigEos;
use crate::configmigrate::truthy;
use crate::error::{Error, raised};

/// Marker for the providers that calculate the PV forecast from the planes of the PV system.
const PV_PLANES: &str = "pvforecast.planes";
const TIBBER_TOKEN: &str = "elecprice.tibber.access_token";
const YEAR_ENERGY: &str = "load.loadakkudoktor.loadakkudoktor_year_energy_kwh";

/// The providers of a prediction with the dotted names of the settings each one needs.
pub type Providers = &'static [(&'static str, &'static [&'static str])];

/// `PROVIDER_REQUIREMENTS`: the settings each provider needs, by prediction. A provider
/// without required settings has an empty list, so a new provider needs a decision here.
pub const PROVIDER_REQUIREMENTS: &[(&str, Providers)] = &[
    (
        "pvforecast",
        &[
            ("PVForecastAkkudoktor", &[PV_PLANES]),
            ("PVForecastAdaptiveAkkudoktor", &[PV_PLANES]),
            ("PVForecastForecastSolar", &[PV_PLANES]),
            ("PVForecastPVLib", &[PV_PLANES]),
            (
                "PVForecastSolcast",
                &["pvforecast.solcast.api_key", "pvforecast.solcast.site_id"],
            ),
            // Without a site_id PVNode needs the planes, see `check_pv`.
            ("PVForecastPVNode", &["pvforecast.pvnode.api_key"]),
            (
                "PVForecastVrm",
                &["pvforecast.vrm.token", "pvforecast.vrm.site_id"],
            ),
            // Outside of the add-on base_url and token are needed, see `check_pv`.
            (
                "PVForecastHomeAssistant",
                &["pvforecast.homeassistant.entity_id"],
            ),
            ("PVForecastImport", &[]),
        ],
    ),
    (
        "weather",
        &[
            ("BrightSky", &[]),
            ("ClearOutside", &[]),
            ("OpenMeteo", &[]),
            ("WeatherImport", &[]),
        ],
    ),
    (
        "elecprice",
        &[
            ("ElecPriceAkkudoktor", &[]),
            ("ElecPriceEnergyCharts", &[]),
            ("ElecPriceResidualLoad", &[]),
            ("ElecPriceSMARD", &[]),
            (
                "ElecPriceFixed",
                &["elecprice.elecpricefixed.elecprice_marketprice_amt_kwh.windows"],
            ),
            ("ElecPriceTibber", &[TIBBER_TOKEN]),
            ("ElecPriceImport", &[]),
        ],
    ),
    (
        "elecfee",
        // ElecFeeFixed needs at least one of its fees, see `check_prices`.
        &[("ElecFeeFixed", &[]), ("ElecFeeImport", &[])],
    ),
    (
        "feedintariff",
        &[
            ("FeedInTariffAkkudoktor", &[]),
            ("FeedInTariffDvhubOnline", &[]),
            ("FeedInTariffEnergyCharts", &[]),
            ("FeedInTariffSMARD", &[]),
            // FeedInTariffTibber uses the access token of the electricity price.
            ("FeedInTariffTibber", &[TIBBER_TOKEN]),
            (
                "FeedInTariffFixed",
                &["feedintariff.feedintarifffixed.feed_in_tariff_amt_kwh.windows"],
            ),
            ("FeedInTariffImport", &[]),
        ],
    ),
    (
        "load",
        &[
            ("LoadAkkudoktor", &[YEAR_ENERGY]),
            (
                "LoadAkkudoktorAdjusted",
                &[YEAR_ENERGY, "measurement.load_emr_keys"],
            ),
            ("LoadVrm", &["load.vrm.token", "load.vrm.site_id"]),
            ("LoadImport", &[]),
        ],
    ),
];

/// `ELECFEE_FIXED_FEES`: at least one of them has to be set.
const ELECFEE_FIXED_FEES: [&str; 4] = [
    "elecfee.elecfeefixed.consumption_amt_kwh.windows",
    "elecfee.elecfeefixed.consumption_percent_amt.windows",
    "elecfee.elecfeefixed.feedin_amt_kwh.windows",
    "elecfee.elecfeefixed.feedin_percent_amt.windows",
];

/// `PLANE_REQUIREMENTS`: the settings every plane needs, by PV provider.
fn plane_requirements(provider: &str) -> Option<&'static [&'static str]> {
    Some(match provider {
        "PVForecastAkkudoktor" => &[
            "peakpower",
            "surface_tilt",
            "surface_azimuth",
            "inverter_paco",
        ],
        "PVForecastForecastSolar" => &["peakpower", "surface_tilt", "surface_azimuth"],
        "PVForecastPVLib" => &[
            "surface_tilt",
            "surface_azimuth",
            "module_model",
            "inverter_model",
            "modules_per_string",
            "strings_per_inverter",
        ],
        _ => return None,
    })
}

/// `name in PLACEHOLDERS and value == PLACEHOLDERS[name]`: defaults that are examples, not a
/// working setup.
fn is_placeholder(name: &str, value: &Value) -> bool {
    match name {
        "pvforecast.vrm.token" | "load.vrm.token" => py_eq(value, &"your-token".into()),
        "pvforecast.vrm.site_id" | "load.vrm.site_id" => py_eq(value, &12345.into()),
        _ => false,
    }
}

/// `config_value(config, name)`: a value by its dotted name, `None` if there is none.
fn value<'a>(config: &'a Value, name: &str) -> &'a Value {
    name.split('.').fold(config, |value, key| match value {
        Value::Dict(dict) => dict.get_str(key).unwrap_or(&Value::None),
        _ => &Value::None,
    })
}

/// The value if Python takes it as true.
fn given<'a>(config: &'a Value, name: &str) -> Option<&'a Value> {
    Some(value(config, name)).filter(|value| truthy(value))
}

fn provider(config: &Value, prediction: &str) -> Option<String> {
    given(config, &format!("{prediction}.provider")).map(Value::str)
}

/// `_is_empty(value)`: a configuration value is not set.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Str(text) => eos_time::pystr::strip(text).is_empty(),
        Value::None => true,
        Value::List(items) => items.is_empty(),
        Value::Dict(dict) => dict.is_empty(),
        _ => false,
    }
}

/// The entries of `mapping.items()`, none for any other value.
fn entries(mapping: &Value) -> impl Iterator<Item = (String, &Value)> {
    let dict = match mapping {
        Value::Dict(dict) => Some(dict),
        _ => None,
    };
    dict.into_iter()
        .flat_map(|dict| dict.iter().map(|(key, value)| (key.str(), value)))
}

/// `mapping.get(key)` of a dict.
fn get<'a>(mapping: &'a Value, key: &str) -> &'a Value {
    value(mapping, key)
}

/// `_missing(config, *names)`.
fn missing(config: &Value, name: &str) -> Option<String> {
    let value = value(config, name);
    if is_empty(value) {
        Some(format!("{name} is not set."))
    } else if is_placeholder(name, value) {
        Some(format!("{name} is still the example value."))
    } else {
        None
    }
}

/// `_homeassistant_access(config, name, addon)`: as an add-on EOS reaches Home Assistant
/// through the Supervisor, outside of an add-on it needs a `base_url` and a `token`.
fn homeassistant_access(config: &Value, name: &str, addon: bool) -> Option<String> {
    let no_url = is_empty(value(config, &format!("{name}.base_url")));
    let token = format!("{name}.token");
    if addon {
        return (!no_url || !is_empty(value(config, &token))).then(|| {
            format!(
                "EOS runs as a Home Assistant add-on and reaches Home Assistant through the \
                 Supervisor: remove {name}.base_url and {token}."
            )
        });
    }
    if no_url {
        return Some(format!(
            "EOS does not run as a Home Assistant add-on: set {name}.base_url and {token}."
        ));
    }
    missing(config, &token)
}

fn planes(config: &Value) -> Vec<&Value> {
    match value(config, PV_PLANES) {
        Value::List(planes) => planes
            .iter()
            .filter(|plane| matches!(plane, Value::Dict(_)))
            .collect(),
        _ => Vec::new(),
    }
}

/// `_provider_requirements(config, prediction, provider)`.
fn provider_requirements(config: &Value, prediction: &str, provider: &str) -> Vec<String> {
    let names = PROVIDER_REQUIREMENTS
        .iter()
        .find(|(name, _)| *name == prediction)
        .and_then(|(_, providers)| providers.iter().find(|(id, _)| *id == provider))
        .map_or(&[][..], |(_, names)| *names);
    let mut todo = Vec::new();
    for name in names {
        if *name != PV_PLANES {
            todo.extend(missing(config, name));
            continue;
        }
        let planes = planes(config);
        if plane_requirements(provider).is_some_and(|names| !names.contains(&"peakpower")) {
            // PVLib calculates the power from the module and inverter models.
            if planes.is_empty() {
                todo.push(format!(
                    "{provider} needs at least one plane in {PV_PLANES}."
                ));
            }
        } else if !planes.iter().any(|plane| truthy(get(plane, "peakpower"))) {
            todo.push(format!(
                "{provider} needs at least one plane with a peakpower in {PV_PLANES}."
            ));
        }
    }
    todo
}

/// `_device_ids(config, kind)`.
fn device_ids(config: &Value, kind: &str) -> Vec<String> {
    entries(value(config, &format!("devices.{kind}")))
        .map(|(id, _)| id)
        .collect()
}

fn check_location(config: &Value, default_location: Option<(&Value, &Value)>) -> Vec<String> {
    let latitude = value(config, "general.latitude");
    let longitude = value(config, "general.longitude");
    if matches!(latitude, Value::None) || matches!(longitude, Value::None) {
        return vec!["Latitude and longitude are not set.".into()];
    }
    let mut todo = Vec::new();
    if default_location.is_some_and(|(lat, lon)| py_eq(lat, latitude) && py_eq(lon, longitude)) {
        todo.push(format!(
            "Latitude and longitude are still the default values ({}, {}). \
             Set the location of your home.",
            latitude.str(),
            longitude.str()
        ));
    }
    if given(config, "general.timezone").is_none() {
        todo.push(
            "EOS has no time zone for this location. Check latitude and longitude or set \
             general.timezone_override."
                .into(),
        );
    }
    todo
}

fn check_horizon(config: &Value) -> Vec<String> {
    let mut todo = Vec::new();
    let horizon = value(config, "optimization.horizon_hours");
    let prediction = value(config, "prediction.hours");
    if matches!(horizon, Value::Int(_) | Value::Float(_) | Value::Bool(_))
        && (matches!(prediction, Value::None)
            || try_py_compare(prediction, horizon, CompareOp::Lt).unwrap_or(false))
    {
        todo.push(format!(
            "prediction.hours ({}) is shorter than optimization.horizon_hours ({}). \
             Optimization runs fail until the predictions cover the optimization horizon.",
            prediction.str(),
            horizon.str()
        ));
    }
    if value(config, "ems.mode").as_str_like() == Some("DISABLED") {
        todo.push(
            "ems.mode is DISABLED: EOS does not run the energy management. Set it to \
             OPTIMIZATION to get a plan, or to PREDICTION to only update the predictions."
                .into(),
        );
    }
    todo
}

fn check_pv(config: &Value, addon: bool) -> Vec<String> {
    let Some(provider) = provider(config, "pvforecast") else {
        return vec![
            "No PV forecast provider is selected, but EOS can not plan without a PV forecast. \
             If you have no PV system, select PVForecastImport and import a forecast of zeros."
                .into(),
        ];
    };
    let mut todo = provider_requirements(config, "pvforecast", &provider);
    let planes = planes(config);
    let local = provider == "PVForecastAkkudoktor"
        && value(config, "pvforecast.akkudoktor.backend").as_str_like() == Some("local");
    if !local && let Some(names) = plane_requirements(&provider) {
        // The forecast is calculated for every plane.
        for (index, plane) in planes.iter().enumerate() {
            let missing: Vec<_> = names
                .iter()
                .copied()
                .filter(|name| is_empty(get(plane, name)))
                .collect();
            if !missing.is_empty() {
                todo.push(format!(
                    "Plane {index} of {PV_PLANES} has no {}.",
                    missing.join(", ")
                ));
            }
        }
    }
    match provider.as_str() {
        "PVForecastAdaptiveAkkudoktor" => {
            // Each plane learns from its own measurement, or all from the total.
            let total = value(config, "pvforecast.adaptive.total_measurement_key");
            let own = |plane: &&Value| {
                Some(get(plane, "measurement_key"))
                    .filter(|k| truthy(k))
                    .map(Value::str)
            };
            let keys: Vec<_> = planes
                .iter()
                .enumerate()
                .map(|(index, plane)| own(plane).unwrap_or_else(|| format!("plane_{index}")))
                .collect();
            if is_empty(total) && planes.iter().any(|plane| own(plane).is_none()) {
                todo.push(format!(
                    "PVForecastAdaptiveAkkudoktor needs \
                     pvforecast.adaptive.total_measurement_key, or a measurement_key for each \
                     plane of {PV_PLANES}."
                ));
            }
            if keys.len() != keys.iter().collect::<BTreeSet<_>>().len()
                || (!is_empty(total) && keys.contains(&total.str()))
            {
                todo.push(format!(
                    "The measurement keys of the planes in {PV_PLANES} and \
                     pvforecast.adaptive.total_measurement_key must be distinct."
                ));
            }
        }
        "PVForecastPVNode" => {
            let complete = |plane: &&Value| {
                ["peakpower", "surface_tilt", "surface_azimuth"]
                    .iter()
                    .all(|key| !matches!(get(plane, key), Value::None))
            };
            if is_empty(value(config, "pvforecast.pvnode.site_id")) && !planes.iter().any(complete)
            {
                todo.push(format!(
                    "PVForecastPVNode needs pvforecast.pvnode.site_id, or a plane with \
                     peakpower, surface_tilt and surface_azimuth in {PV_PLANES}."
                ));
            }
        }
        "PVForecastHomeAssistant" => {
            todo.extend(homeassistant_access(
                config,
                "pvforecast.homeassistant",
                addon,
            ));
        }
        _ => {}
    }
    todo
}

fn check_weather(config: &Value) -> Vec<String> {
    match provider(config, "weather") {
        None => vec!["No weather provider is selected.".into()],
        Some(provider) => provider_requirements(config, "weather", &provider),
    }
}

fn check_prices(config: &Value) -> Vec<String> {
    let mut todo = match provider(config, "elecprice") {
        None => vec![
            "No electricity price provider is selected. EOS needs the price of electricity \
             from the grid to optimize."
                .into(),
        ],
        Some(provider) => provider_requirements(config, "elecprice", &provider),
    };
    if let Some(provider) = provider(config, "elecfee") {
        todo.extend(provider_requirements(config, "elecfee", &provider));
        if provider == "ElecFeeFixed"
            && ELECFEE_FIXED_FEES
                .iter()
                .all(|name| is_empty(value(config, name)))
        {
            todo.push("ElecFeeFixed is selected, but no fee is set.".into());
        }
    }
    if let Some(provider) = provider(config, "feedintariff") {
        todo.extend(provider_requirements(config, "feedintariff", &provider));
    }
    // Tibber prices and feed-in share their access token: report it once.
    let mut seen = BTreeSet::new();
    todo.retain(|item| seen.insert(item.clone()));
    todo
}

/// `hint_prices(config)`: a feed-in tariff is not needed to plan.
fn hint_prices(config: &Value) -> Vec<String> {
    if provider(config, "feedintariff").is_some() {
        return Vec::new();
    }
    vec![
        "No feed-in tariff provider is selected, so EOS plans with a feed-in tariff of 0. \
         Select one if you are paid for the energy you feed into the grid."
            .into(),
    ]
}

fn check_load(config: &Value) -> Vec<String> {
    match provider(config, "load") {
        None => vec![
            "No load provider is selected. EOS needs a forecast of your consumption to optimize."
                .into(),
        ],
        Some(provider) => provider_requirements(config, "load", &provider),
    }
}

fn check_devices(config: &Value) -> Vec<String> {
    if ["batteries", "electric_vehicles", "home_appliances"]
        .iter()
        .all(|kind| device_ids(config, kind).is_empty())
    {
        return vec![
            "No battery, electric vehicle or home appliance is configured, so there is \
             nothing EOS can schedule."
                .into(),
        ];
    }
    // The packaged profiles are generic: the unit has to give its size.
    let mut todo = Vec::new();
    for (kind, setting) in [
        ("batteries", "nominal_capacity_wh"),
        ("electric_vehicles", "nominal_capacity_wh"),
        ("inverters", "nominal_power_w"),
    ] {
        for (id, device) in entries(value(config, &format!("devices.{kind}"))) {
            if matches!(device, Value::Dict(_))
                && matches!(get(device, &format!("effective_{setting}")), Value::None)
            {
                todo.push(format!(
                    "{id} has no {setting}: its profile does not give one. Set \
                     profile_adjustment.{setting}, or select a profile that has it."
                ));
            }
        }
    }

    // The planning needs an inverter, and each battery exactly one inverter.
    let inverters: Vec<_> = entries(value(config, "devices.inverters")).collect();
    if inverters.is_empty() {
        todo.push(
            "No inverter is configured. EOS needs one to plan the energy flows of PV, \
             battery and grid."
                .into(),
        );
    }
    let batteries = device_ids(config, "batteries");
    let mut attached: Vec<(String, &str)> = Vec::new();
    for (id, inverter) in &inverters {
        let battery = match get(inverter, "battery_id") {
            Value::None => continue,
            battery => battery.str(),
        };
        if !batteries.contains(&battery) {
            todo.push(format!(
                "{id} refers to battery {battery}, which is not configured in \
                 devices.batteries."
            ));
        }
        attached.push((battery, id));
    }
    for battery in &batteries {
        let owners: Vec<_> = attached
            .iter()
            .filter(|(id, _)| id == battery)
            .map(|(_, inverter)| *inverter)
            .collect();
        if owners.is_empty() {
            todo.push(format!(
                "{battery} has no inverter: set battery_id of an inverter to it."
            ));
        } else if owners.len() > 1 {
            todo.push(format!(
                "{battery} has more than one inverter ({}).",
                owners.join(", ")
            ));
        }
    }
    todo
}

/// The batteries, then the vehicles: the devices with a state of charge.
fn soc_devices(config: &Value) -> Vec<String> {
    let mut ids = device_ids(config, "batteries");
    ids.extend(device_ids(config, "electric_vehicles"));
    ids
}

fn check_measurements(config: &Value) -> Vec<String> {
    if given(config, "adapter.provider").is_some() {
        // The mapping of the Home Assistant adapter is checked in its own area.
        return Vec::new();
    }
    let ids = soc_devices(config);
    let devices = if ids.is_empty() {
        String::new()
    } else {
        format!(" of {}", ids.join(", "))
    };
    vec![format!(
        "No adapter is selected, so no source for the state of charge{devices} is known. \
         Select an adapter, or make sure your own system sends the state of charge with \
         PUT /v1/measurement/value."
    )]
}

/// `_resolve_measurement_key(key, registered)`: a legacy key with underscores stands for the
/// one registered key it matches, as in the Home Assistant adapter.
fn resolve_measurement_key(key: String, registered: &BTreeSet<String>) -> String {
    if registered.contains(&key) {
        return key;
    }
    let mut aliases = registered
        .iter()
        .filter(|name| name.replace('-', "_") == key);
    match (aliases.next(), aliases.next()) {
        (Some(only), None) => only.clone(),
        _ => key,
    }
}

fn check_homeassistant(config: &Value, addon: bool) -> Vec<String> {
    const NAME: &str = "adapter.homeassistant";
    let selected = match value(config, "adapter.provider") {
        Value::List(ids) => ids
            .iter()
            .any(|id| id.as_str_like() == Some("HomeAssistant")),
        // `"HomeAssistant" in provider` of a text.
        other => other
            .as_str_like()
            .is_some_and(|text| text.contains("HomeAssistant")),
    };
    if !selected {
        return Vec::new();
    }
    let mut todo: Vec<String> = homeassistant_access(config, NAME, addon)
        .into_iter()
        .collect();
    let registered: BTreeSet<_> = match value(config, "devices.measurement_keys") {
        Value::List(keys) => keys.iter().map(Value::str).collect(),
        _ => BTreeSet::new(),
    };
    let mapped: BTreeSet<_> = entries(value(
        config,
        &format!("{NAME}.device_measurement_entity_ids"),
    ))
    .filter(|(_, entity)| truthy(entity))
    .map(|(key, _)| resolve_measurement_key(key, &registered))
    .collect();
    for id in soc_devices(config) {
        let key = format!("{id}-soc-factor");
        if !mapped.contains(&key) {
            todo.push(format!(
                "No Home Assistant entity is set for the state of charge of {id} ({key}) in \
                 {NAME}.device_measurement_entity_ids."
            ));
        }
    }
    if is_empty(value(
        config,
        &format!("{NAME}.device_instruction_entity_ids"),
    )) {
        todo.push(format!(
            "{NAME}.device_instruction_entity_ids is not set, so EOS writes no instructions \
             to Home Assistant and your automations get nothing to act on."
        ));
    }
    todo
}

/// `config_readiness(config, default_location=..., addon=...)` as the dump of a
/// `ConfigReadiness`: `ready`, the `areas` and the `hints`.
#[must_use]
pub fn config_readiness(
    config: &Value,
    default_location: Option<(&Value, &Value)>,
    addon: bool,
) -> Value {
    let areas = [
        ("location", check_location(config, default_location)),
        ("horizon", check_horizon(config)),
        ("pv", check_pv(config, addon)),
        ("weather", check_weather(config)),
        ("prices", check_prices(config)),
        ("load", check_load(config)),
        ("devices", check_devices(config)),
        ("measurements", check_measurements(config)),
        ("homeassistant", check_homeassistant(config, addon)),
    ];
    let ready = areas.iter().all(|(_, todo)| todo.is_empty());
    let texts = |items: Vec<String>| Value::List(items.into_iter().map(Value::Str).collect());
    let hints = areas
        .iter()
        .map(|(area, _)| {
            let hints = if *area == "prices" {
                hint_prices(config)
            } else {
                Vec::new()
            };
            ((*area).to_owned(), texts(hints))
        })
        .collect();
    let areas = areas
        .into_iter()
        .map(|(area, todo)| (area.to_owned(), texts(todo)))
        .collect();
    Value::Dict(Dict::from_str_pairs(vec![
        ("ready".into(), Value::Bool(ready)),
        ("areas".into(), Value::Dict(Dict::from_str_pairs(areas))),
        ("hints".into(), Value::Dict(Dict::from_str_pairs(hints))),
    ]))
}

impl ConfigEos {
    /// `server/eos.py:fastapi_config_readiness_get` for the running configuration.
    ///
    /// # Errors
    ///
    /// The errors of the dump (a computed field that raises).
    pub fn readiness(&self) -> Result<Value, Error> {
        let nested =
            |name: &str, value| Value::Dict(Dict::from_str_pairs(vec![(name.into(), value)]));
        let options = DumpOptions {
            // The entity ids are not needed and would be fetched from Home Assistant.
            exclude: Some(nested(
                "adapter",
                nested(
                    "homeassistant",
                    Value::Set(vec!["homeassistant_entity_ids".into()]),
                ),
            )),
            ..DumpOptions::default()
        };
        self.scoped(|| {
            let config = model_dump_json_mode(self.instance(), &options)
                .map_err(|e| raised(e.class, e.message))?;
            let defaults = self.classes().section("general");
            let default = |name: &str| {
                defaults
                    .and_then(|class| class.fields.iter().find(|field| field.name == name))
                    .map_or(Value::None, |field| match &field.field.default {
                        Default::Value(value) => value.clone(),
                        _ => Value::None,
                    })
            };
            Ok(config_readiness(
                &config,
                Some((&default("latitude"), &default("longitude"))),
                is_home_assistant_addon(),
            ))
        })
    }
}
