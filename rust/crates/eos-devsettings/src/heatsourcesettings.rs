//! `devices/settings/heatsourcesettings.py`: the physical settings of staged electric room
//! heat sources and heat pumps.
//!
//! `HeatSourceSettings.drop_retired_fields` logs a warning while it validates; the class
//! takes a [`WarningSink`] that receives the message (Python's `logger.warning`).

use std::fmt;
use std::sync::Arc;

use eos_pydantic::model::{model_construct, model_validate};
use eos_pydantic::schema::{Config, Extra, Field, ModelClass, Type};
use eos_pydantic::serialize::{DumpOptions, model_dump};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};

use crate::common::{
    ClassRegistry, after, before, field, float_of, is_blank, model_after, model_before,
    settings_base_config, settings_base_with, str_dict, value_error, x_scope,
};
use crate::devicebasesettings::devices_base_settings_builder;
use crate::heatpump::{
    HEAT_PUMP_PRESET_IDS, HeatPumpPresets, heat_pump_defrost_settings,
    heat_pump_electrical_settings, heat_pump_profile, literal, water_heating_curve,
};

/// What each measurement key measures, in the order the keys are bound.
pub type MeasurementQuantities = Vec<(String, &'static str)>;

/// `HeatSourceSettings.measurement_quantities`: what each measurement key of a source
/// measures; a key bound twice keeps its first quantity. Both powers are in watts.
#[must_use]
pub fn measurement_quantities(source: &ModelInstance) -> MeasurementQuantities {
    let mut quantities = MeasurementQuantities::new();
    let mut bind = |owner: &ModelInstance, name: &str, quantity: &'static str| {
        if let Some(key) = field(owner, name).as_str_like()
            && !key.is_empty()
            && !quantities.iter().any(|(known, _)| known == key)
        {
            quantities.push((key.to_owned(), quantity));
        }
    };
    bind(source, "electric_power_measurement_key", "power");
    bind(source, "thermal_power_measurement_key", "power");
    if let Value::Model(heat_pump) = field(source, "heat_pump") {
        bind(
            heat_pump,
            "delivery_temperature_measurement_key",
            "temperature",
        );
        bind(
            heat_pump,
            "source_temperature_measurement_key",
            "temperature",
        );
    }
    quantities
}

/// `HeatSourceSettings.measurement_keys`: the measurement keys of a source without
/// duplicates.
#[must_use]
pub fn measurement_keys(source: &ModelInstance) -> Vec<String> {
    measurement_quantities(source)
        .into_iter()
        .map(|(key, _)| key)
        .collect()
}

/// `RETIRED_FIELDS`: settings of the former staged heat model that a configuration may
/// still hold.
pub const RETIRED_FIELDS: [&str; 3] = ["stages", "min_run_seconds", "min_pause_seconds"];

/// Receives the messages the validation logs with `logger.warning`.
pub type WarningSink = Arc<dyn Fn(String) + Send + Sync>;

/// An exception of [`resolve_profile`]: its class and `str(exception)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeatSourceError {
    /// The class name (`ValueError`).
    pub class: String,
    /// `str(exception)`.
    pub message: String,
}

impl fmt::Display for HeatSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HeatSourceError {}

impl eos_numeric::PyException for HeatSourceError {
    fn class_name(&self) -> &'static str {
        match self.class.as_str() {
            "ValidationError" => "ValidationError",
            "PydanticSerializationError" => "PydanticSerializationError",
            class => crate::common::static_class(class),
        }
    }
}

impl From<PyErrorValue> for HeatSourceError {
    fn from(error: PyErrorValue) -> Self {
        Self {
            class: error.class,
            message: error.message,
        }
    }
}

/// The configuration of `SettingsBaseModel` with `extra="forbid"`.
fn forbid_config() -> Config {
    Config {
        extra: Extra::Forbid,
        ..settings_base_config()
    }
}

fn factory_of(
    class: Arc<ModelClass>,
) -> impl Fn() -> Result<Value, PyErrorValue> + Send + Sync + 'static {
    // `default_factory=Class` validates no input: the defaults, which the model validators
    // of the classes accept, so the instance equals one built without validation.
    move || model_construct(&class, Vec::new())
}

/// `heatsourcesettings.py:HeatPumpConfiguration` with `validate_map_selection`.
#[must_use]
pub fn heat_pump_configuration() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_configuration))
}

/// Declares the class of [`heat_pump_configuration`], once per process.
fn build_heat_pump_configuration() -> Arc<ModelClass> {
    let profile = heat_pump_profile();
    let defrost = heat_pump_defrost_settings();
    let electrical = heat_pump_electrical_settings();
    settings_base_with("HeatPumpConfiguration", forbid_config())
        .field(
            "preset",
            Type::optional(literal(&HEAT_PUMP_PRESET_IDS)),
            Field::default(Value::None),
        )
        .field(
            "custom_profile",
            Type::optional(Type::Model(profile)),
            Field::default(Value::None),
        )
        .field(
            "delivery_temperature_c",
            Type::optional(Type::Float),
            Field::default(Value::None).allow_inf_nan(false),
        )
        .field(
            "delivery_temperature_measurement_key",
            Type::optional(Type::Str),
            Field::default(Value::None),
        )
        .field(
            "source_temperature_c",
            Type::optional(Type::Float),
            Field::default(Value::None).allow_inf_nan(false),
        )
        .field(
            "source_temperature_measurement_key",
            Type::optional(Type::Str),
            Field::default(Value::None),
        )
        .field(
            "defrost",
            Type::Model(Arc::clone(&defrost)),
            Field::try_factory("HeatPumpDefrostSettings", factory_of(defrost)),
        )
        .field(
            "electrical",
            Type::Model(Arc::clone(&electrical)),
            Field::try_factory("HeatPumpElectricalSettings", factory_of(electrical)),
        )
        .field(
            "heating_curve",
            Type::optional(Type::Model(water_heating_curve())),
            Field::default(Value::None),
        )
        .model_validator(
            "validate_map_selection",
            model_after(|model| {
                if matches!(field(model, "preset"), Value::None)
                    == matches!(field(model, "custom_profile"), Value::None)
                {
                    return Err(value_error(
                        "Select exactly one heat-pump preset or custom profile",
                    ));
                }
                if let Some(key) =
                    field(model, "delivery_temperature_measurement_key").as_str_like()
                    && is_blank(key)
                {
                    return Err(value_error(
                        "Delivery-temperature measurement key must not be blank",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `HeatPumpConfiguration.resolve_profile`: an independent profile of the selected map
/// source.
///
/// # Errors
///
/// `ValueError` without a map source (only for an instance built without validation), the
/// error of the preset catalog, or an error of the dump and validation of the custom
/// profile.
pub fn resolve_profile(
    configuration: &ModelInstance,
    presets: &dyn HeatPumpPresets,
) -> Result<Value, HeatSourceError> {
    let custom_profile = field(configuration, "custom_profile");
    if !matches!(custom_profile, Value::None) {
        if !matches!(custom_profile, Value::Model(_)) {
            return Err(HeatSourceError {
                class: "AttributeError".into(),
                message: format!(
                    "'{}' object has no attribute 'model_dump'",
                    custom_profile.type_name()
                ),
            });
        }
        let data = model_dump(custom_profile, &DumpOptions::default()).map_err(|error| {
            HeatSourceError {
                class: error.class.to_owned(),
                message: error.message,
            }
        })?;
        // `HeatPumpProfile.model_validate`, whatever the class of the instance.
        return model_validate(&heat_pump_profile(), &data, None).map_err(|error| match error {
            eos_pydantic::model::Error::Validation(error) => HeatSourceError {
                class: "ValidationError".into(),
                message: error.to_string(),
            },
            eos_pydantic::model::Error::Raised(error) => error.into(),
        });
    }
    match field(configuration, "preset") {
        Value::None => Err(HeatSourceError {
            class: "ValueError".into(),
            message: "No heat-pump performance map selected".into(),
        }),
        preset => Ok(presets.get_heat_pump_preset(preset)?),
    }
}

/// `drop_retired_fields` (model validator, mode `before`).
fn drop_retired_fields(data: &Value, warnings: &WarningSink) -> Value {
    let Value::Dict(dict) = data else {
        return data.clone();
    };
    let present: Vec<&str> = RETIRED_FIELDS
        .iter()
        .copied()
        .filter(|name| dict.get_str(name).is_some())
        .collect();
    if present.is_empty() {
        return data.clone();
    }
    let device_id = dict.get_str("device_id").unwrap_or(&Value::None);
    warnings(format!(
        "Heat source '{}': the settings {} are retired and ignored; remove them from the \
         configuration.",
        device_id.str(),
        present.join(", ")
    ));
    let mut kept = Dict::new();
    for (key, value) in dict.iter() {
        let retired = matches!(key, Value::Str(key) if RETIRED_FIELDS.contains(&key.as_str()));
        if !retired {
            kept.insert(key.clone(), value.clone());
        }
    }
    Value::Dict(kept)
}

/// `reject_boolean_power` (field validator, mode `before`).
fn reject_boolean_power(value: &Value) -> Result<Value, FnError> {
    if matches!(value, Value::Bool(_)) {
        return Err(value_error(
            "Heat source power must be a finite number of watts",
        ));
    }
    Ok(value.clone())
}

/// `require_nonblank_identifiers` (field validator, mode `after`).
fn require_nonblank_identifiers(value: &Value) -> Result<Value, FnError> {
    if let Some(text) = value.as_str_like()
        && is_blank(text)
    {
        return Err(value_error("Heat source identifiers must not be blank"));
    }
    Ok(value.clone())
}

/// `require_unique_zone_ids` (field validator, mode `after`).
fn require_unique_zone_ids(value: &Value) -> Result<Value, FnError> {
    let zone_ids: Vec<&str> = match value {
        Value::List(items) => items.iter().filter_map(Value::as_str_like).collect(),
        _ => Vec::new(),
    };
    if zone_ids.iter().any(|zone_id| is_blank(zone_id)) {
        return Err(value_error("Heat source zone IDs must not be blank"));
    }
    let duplicated = zone_ids
        .iter()
        .enumerate()
        .any(|(index, zone_id)| zone_ids[..index].contains(zone_id));
    if duplicated {
        return Err(value_error("Heat source zone IDs must be unique"));
    }
    Ok(value.clone())
}

/// Python's truth value of an optional text field.
fn truthy_text(value: &Value) -> bool {
    value.as_str_like().is_some_and(|text| !text.is_empty())
}

/// `validate_source_limits` (model validator, mode `after`).
fn validate_source_limits(model: &ModelInstance) -> Result<(), FnError> {
    if !matches!(
        field(model, "thermal_power_idle_electric_threshold_w"),
        Value::None
    ) && (!truthy_text(field(model, "thermal_power_measurement_key"))
        || !matches!(
            field(model, "thermal_power_is_estimated"),
            Value::Bool(true)
        ))
    {
        return Err(value_error(
            "Electrical idle gating requires an explicitly estimated thermal channel",
        ));
    }
    let minimum = float_of(field(model, "min_electric_power_w")).unwrap_or(f64::NAN);
    let maximum = float_of(field(model, "max_electric_power_w")).unwrap_or(f64::NAN);
    if minimum > maximum {
        return Err(value_error(
            "Minimum electric power must not exceed maximum electric power",
        ));
    }
    let no_zones = matches!(field(model, "zone_ids"), Value::List(items) if items.is_empty());
    if matches!(field(model, "enabled"), Value::Bool(true)) && no_zones {
        return Err(value_error(
            "Enabled heat sources require at least one zone ID",
        ));
    }
    let is_heat_pump = field(model, "kind").as_str_like() == Some("heat_pump");
    if is_heat_pump != !matches!(field(model, "heat_pump"), Value::None) {
        return Err(value_error(
            "Heat-pump sources require a heat_pump map configuration",
        ));
    }
    Ok(())
}

/// `heatsourcesettings.py:HeatSourceSettings`; the warnings of `drop_retired_fields` go to
/// `warnings`. One class per sink: the same sink returns the same class.
#[must_use]
pub fn heat_source_settings(warnings: WarningSink) -> Arc<ModelClass> {
    static CLASSES: ClassRegistry<dyn Fn(String) + Send + Sync> = ClassRegistry::new();
    CLASSES.class(&warnings, || {
        declare_heat_source_settings(Arc::clone(&warnings))
    })
}

/// Declares `HeatSourceSettings` around `warnings`.
fn declare_heat_source_settings(warnings: WarningSink) -> Arc<ModelClass> {
    let price = |description: &str, example: f64| {
        str_dict(vec![
            ("x-scope", x_scope()),
            ("description", Value::from(description)),
            ("examples", Value::List(vec![Value::Float(example)])),
        ])
    };
    devices_base_settings_builder("HeatSourceSettings")
        .config(forbid_config())
        .field(
            "kind",
            literal(&["electric_room", "heat_pump"]),
            Field::default("electric_room"),
        )
        .field(
            "heat_pump",
            Type::optional(Type::Model(heat_pump_configuration())),
            Field::default(Value::None),
        )
        .field("enabled", Type::Bool, Field::default(false))
        .field(
            "max_electric_power_w",
            Type::Float,
            Field::required()
                .gt(0)
                .allow_inf_nan(false)
                .description("Explicit maximum electrical input power in watts."),
        )
        .field(
            "min_electric_power_w",
            Type::Float,
            Field::default(0).ge(0).allow_inf_nan(false).description(
                "Minimum active electrical input power in watts; zero leaves it unspecified.",
            ),
        )
        .field(
            "electric_power_measurement_key",
            Type::optional(Type::Str),
            Field::default(Value::None)
                .description("Optional source electrical power measurement key, in watts."),
        )
        .field(
            "thermal_power_measurement_key",
            Type::optional(Type::Str),
            Field::default(Value::None),
        )
        .field(
            "thermal_power_is_estimated",
            Type::Bool,
            Field::default(false).strict(true),
        )
        .field(
            "thermal_power_idle_electric_threshold_w",
            Type::optional(Type::Float),
            Field::default(Value::None).ge(0).allow_inf_nan(false),
        )
        .field(
            "idle_power_tolerance_w",
            Type::Float,
            Field::default(0).ge(0).allow_inf_nan(false).description(
                "Explicit negative idle-noise tolerance; raw observations are preserved.",
            ),
        )
        .field(
            "zone_ids",
            Type::list(Type::Str),
            Field::factory("list", || Value::List(Vec::new()))
                .description("Unique thermal zone IDs supplied by this source."),
        )
        .field(
            "comfort_penalty_eur_per_kh",
            Type::Float,
            Field::default(100.0)
                .ge(0)
                .allow_inf_nan(false)
                .json_schema_extra(price(
                    "Price of one Kelvin hour of room temperature below the comfort minimum or \
                     above the comfort maximum [EUR/Kh]. High enough that the band behaves as a \
                     hard one. With several sources the highest value applies.",
                    100.0,
                )),
        )
        .field(
            "shortfall_price_first_eur_per_kh",
            Type::Float,
            Field::default(0.5)
                .ge(0)
                .allow_inf_nan(false)
                .json_schema_extra(price(
                    "Price of one Kelvin hour of room temperature up to 0.5 K below the comfort \
                     minimum [EUR/Kh], weighted with the presence probability of the slot \
                     (expected cost).",
                    0.5,
                )),
        )
        .field(
            "shortfall_price_second_eur_per_kh",
            Type::Float,
            Field::default(2.0)
                .ge(0)
                .allow_inf_nan(false)
                .json_schema_extra(price(
                    "Price of one Kelvin hour 0.5 to 1.5 K below the comfort minimum [EUR/Kh], \
                     weighted with the presence probability of the slot. Beyond 1.5 K the \
                     comfort price applies.",
                    2.0,
                )),
        )
        .field(
            "protection_penalty_eur_per_kh",
            Type::Float,
            Field::default(1000.0)
                .ge(0)
                .allow_inf_nan(false)
                .json_schema_extra(price(
                    "Additional price of one Kelvin hour below the protection minimum (frost, \
                     damp) [EUR/Kh]. With several sources the highest value applies.",
                    1000.0,
                )),
        )
        .model_validator(
            "drop_retired_fields",
            model_before(move |data| Ok(drop_retired_fields(data, &warnings))),
        )
        .field_validator(
            &["max_electric_power_w", "min_electric_power_w"],
            "reject_boolean_power",
            before(reject_boolean_power),
        )
        .field_validator(
            &[
                "device_id",
                "electric_power_measurement_key",
                "thermal_power_measurement_key",
            ],
            "require_nonblank_identifiers",
            after(require_nonblank_identifiers),
        )
        .field_validator(
            &["zone_ids"],
            "require_unique_zone_ids",
            after(require_unique_zone_ids),
        )
        .model_validator(
            "validate_source_limits",
            model_after(validate_source_limits),
        )
        .build()
}
