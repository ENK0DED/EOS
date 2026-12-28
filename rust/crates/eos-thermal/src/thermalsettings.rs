//! `thermal/thermalsettings.py`: the optional thermal shadow-planning settings, separate
//! from device communication. The four settings models and
//! `require_thermal_control_disabled`.
//!
//! `thermalsettings.py` reads no configuration and no singleton; its base class
//! `SettingsBaseModel` is the stand-in of `crate::presence` (`// WAITING
//! (eos-commonsettings)`).

use std::sync::{Arc, OnceLock};

use eos_pydantic::model::{Error as ModelError, model_validate};
use eos_pydantic::schema::{
    Config, Extra, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass, Type,
};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::{Dict, PyErrorValue, Value, unhashable_type};
use eos_time::pystr;

use crate::error::{Error, Result};
use crate::fields::get;
use crate::presence::{pydantic_base_config, settings_base_model};
use crate::pyops::{attribute, equals, truth};
use crate::thermaldistribution::thermal_distribution_settings;
use crate::thermalmodels::{
    finite_number, model_after, thermal_building_rc2_parameters, thermal_comfort_band,
    thermal_rc2_parameters,
};
use crate::thermaltracking::thermal_tracking_settings;

/// `model_config = ConfigDict(extra="forbid")` over the configuration of
/// `SettingsBaseModel`.
fn forbid() -> Config {
    Config {
        extra: Extra::Forbid,
        ..pydantic_base_config()
    }
}

/// `{"x-scope": [str(ConfigScope.UNUSED)]}`.
fn unused() -> Value {
    let mut scope = Dict::new();
    scope.insert(
        Value::from("x-scope"),
        Value::List(vec![Value::from("UNUSED")]),
    );
    Value::Dict(scope)
}

/// `str | None`.
fn optional_text() -> Type {
    Type::optional(Type::Str)
}

/// `value.strip()` is empty for a text value.
fn blank(value: &Value) -> bool {
    value
        .as_str_like()
        .is_some_and(|text| pystr::strip(text).is_empty())
}

/// An after field validator that refuses a blank text with `message`.
fn nonblank(message: &'static str) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(
        move |value: &Value, _: &Info| -> std::result::Result<Value, FnError> {
            if !matches!(value, Value::None) && blank(value) {
                return Err(FnError::Value(message.to_owned()));
            }
            Ok(value.clone())
        },
    ))
}

/// The instance built by validating an empty dict, for a `default_factory` of a model.
fn default_instance(class: &Arc<ModelClass>) -> std::result::Result<Value, PyErrorValue> {
    model_validate(class, &Value::Dict(Dict::new()), None).map_err(|error| match error {
        ModelError::Raised(raised) => raised,
        ModelError::Validation(error) => PyErrorValue {
            class: "ValidationError".to_owned(),
            message: error.to_string(),
        },
    })
}

/// `isinstance(value, class)`: the class of a model instance or one of its bases.
fn is_instance(value: &Value, class: &Arc<ModelClass>) -> bool {
    let Value::Model(model) = value else {
        return false;
    };
    let mut pending = vec![Arc::clone(&model.class)];
    while let Some(current) = pending.pop() {
        if Arc::ptr_eq(&current, class) {
            return true;
        }
        pending.extend(current.bases.iter().cloned());
    }
    false
}

/// `ThermalDistributionMeasurementBindings`: explicit temperature channels for physical
/// distribution-state meanings.
#[must_use]
pub fn thermal_distribution_measurement_bindings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ModelBuilder::new("ThermalDistributionMeasurementBindings")
            .config(forbid())
            .subclass_of(settings_base_model());
        for name in BINDING_KEYS {
            builder = builder.field(name, optional_text(), Field::default(Value::None));
        }
        builder
            .field_validator(
                &["*"],
                "require_nonblank_keys",
                nonblank("Distribution temperature measurement keys must not be blank"),
            )
            .build()
    })
}

/// The fields of `ThermalDistributionMeasurementBindings`, in their order.
const BINDING_KEYS: [&str; 4] = [
    "air_temperature_measurement_key",
    "water_temperature_measurement_key",
    "emitter_temperature_measurement_key",
    "buffer_temperature_measurement_key",
];

/// `ThermalDistributionObserverSettings`: an opt-in solid/slab observer with an explicitly
/// accepted initial-state width.
#[must_use]
pub fn thermal_distribution_observer_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalDistributionObserverSettings")
            .config(forbid())
            .subclass_of(settings_base_model())
            .field(
                "maximum_emitter_uncertainty_c",
                finite_number(),
                Field::required().gt(0),
            )
            .field(
                "maximum_steps",
                Type::Int,
                Field::default(20000).strict(true).gt(0).le(200_000),
            )
            .build()
    })
}

/// `ThermalZoneSettings.require_enabled_zone_inputs`: reads the attributes as the
/// reference does, so a constructed instance raises the reference's exceptions.
fn require_enabled_zone_inputs(model: &Value) -> std::result::Result<(), FnError> {
    let fail = |error: &Error| FnError::Other(raised(error));
    let field = |value: &Value, name: &str| -> std::result::Result<Value, FnError> {
        attribute(value, name).cloned().map_err(|e| fail(&e))
    };
    let value_error = |message: &str| Err(FnError::Value(message.to_owned()));
    if truth(&field(model, "enabled")?)
        && (matches!(
            field(model, "room_temperature_measurement_key")?,
            Value::None
        ) || matches!(field(model, "comfort")?, Value::None)
            || matches!(field(model, "model_reference")?, Value::None))
    {
        return value_error(
            "Enabled thermal zones require room_temperature_measurement_key, comfort and \
             model_reference",
        );
    }
    let distribution = field(model, "distribution")?;
    let kind = match &distribution {
        Value::None => Value::from("direct"),
        distribution => field(distribution, "kind")?,
    };
    let is_kind = |name: &str| equals(&kind, &Value::from(name)).map_err(|e| fail(&e));
    if !matches!(
        field(model, "state_room_observation_window_seconds")?,
        Value::None
    ) && !is_kind("direct")?
    {
        return value_error(
            "A room observation window is only available without a distribution state model",
        );
    }
    let bindings = field(model, "distribution_measurements")?;
    // `bindings.model_dump()`: the fields of the instance, whatever its class.
    let Value::Model(instance) = &bindings else {
        return Err(fail(&Error::Other {
            class: "AttributeError",
            message: format!(
                "'{}' object has no attribute 'model_dump'",
                bindings.type_name()
            ),
        }));
    };
    // `{...}[kind]`: the `TypeError` of an unhashable key, else the `KeyError`.
    if let Some(name) = unhashable_type(&kind) {
        return Err(fail(&Error::Type(format!("unhashable type: '{name}'"))));
    }
    let allowed: &[&str] = if is_kind("direct")? {
        &[]
    } else if is_kind("air")? {
        &["air_temperature_measurement_key"]
    } else if is_kind("water")? {
        &BINDING_KEYS[1..]
    } else {
        return Err(FnError::Other(PyErrorValue {
            class: "KeyError".to_owned(),
            message: kind.repr(),
        }));
    };
    let dumped = instance
        .dict
        .iter()
        .filter(|(key, _)| instance.class.field(key).is_some());
    for (key, value) in dumped {
        if !matches!(value, Value::None) && !allowed.contains(&key.as_str()) {
            return value_error(
                "Distribution measurement bindings must match the selected state model",
            );
        }
    }
    if !matches!(field(model, "distribution_observer")?, Value::None) && !is_kind("water")? {
        return value_error("An emitter observer requires a water distribution");
    }
    if is_kind("water")? {
        // `getattr(self.distribution, "buffer", None)`.
        let buffer = get(&distribution, "buffer").unwrap_or(&Value::None);
        if matches!(buffer, Value::None)
            && !matches!(
                field(&bindings, "buffer_temperature_measurement_key")?,
                Value::None
            )
        {
            return value_error("A buffer measurement binding requires a configured buffer state");
        }
    }
    let parameters = field(model, "model_parameters")?;
    if !is_kind("direct")?
        && !matches!(parameters, Value::None)
        && !is_instance(&parameters, thermal_building_rc2_parameters())
    {
        return value_error(
            "Air/water distribution requires a source-independent thermal building model",
        );
    }
    Ok(())
}

/// `ThermalZoneSettings`: a staged room zone and its measurement bindings.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn thermal_zone_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let optional_key = |description: &str| Field::default(Value::None).description(description);
        ModelBuilder::new("ThermalZoneSettings")
            .config(forbid())
            .subclass_of(settings_base_model())
            .field(
                "zone_id",
                Type::Str,
                Field::required()
                    .min_length(1)
                    .description("Stable ID matching the zones map key."),
            )
            .field(
                "enabled",
                Type::Bool,
                Field::default(false).description("Whether this staged zone is complete for use."),
            )
            .field(
                "room_temperature_measurement_key",
                optional_text(),
                optional_key("Room temperature measurement key, in degrees Celsius."),
            )
            .field(
                "presence_measurement_key",
                optional_text(),
                optional_key("Optional presence measurement key; missing data is not absence."),
            )
            .field(
                "presence_area_id",
                optional_text(),
                optional_key("Optional area in the native learned presence provider."),
            )
            .field(
                "model_reference",
                optional_text(),
                optional_key("Opaque thermal model identifier; never imported or loaded here."),
            )
            .field(
                "model_parameters",
                Type::Union(vec![
                    Type::Model(Arc::clone(thermal_building_rc2_parameters())),
                    Type::Model(Arc::clone(thermal_rc2_parameters())),
                    Type::None,
                ]),
                optional_key("Optional calibrated model; otherwise estimate from native history."),
            )
            .field(
                "outdoor_temperature_measurement_key",
                optional_text(),
                Field::default(Value::None),
            )
            .field(
                "state_history_hours",
                Type::Int,
                Field::default(48).strict(true).ge(1).le(168),
            )
            .field(
                "minimum_state_history_hours",
                Type::Int,
                Field::default(12).strict(true).ge(1).le(168),
            )
            .field(
                "state_room_observation_window_seconds",
                Type::optional(Type::Int),
                Field::default(Value::None)
                    .strict(true)
                    .ge(300)
                    .le(3600)
                    .description(
                        "Optional: use the mean of the measured room values over this window \
                         before the newest measurement as the room start value, instead of the \
                         single newest raw value (for sensors that report in coarse steps or \
                         bursts). Null keeps the raw value. Not available with an air/water \
                         distribution state model.",
                    ),
            )
            .field(
                "recovery_max_heating_rate_kelvin_per_hour",
                Type::optional(finite_number()),
                Field::default(Value::None)
                    .gt(0)
                    .le(20)
                    .description(
                        "Not used yet: the setting has no effect. Optional: when the room starts \
                         below the comfort minimum, the initial recovery aims at a rise of at \
                         most this many kelvin per hour (raised automatically if the minimum \
                         could not be reached in time). Null keeps the immediate-target recovery \
                         at full available power.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "comfort",
                Type::optional(Type::Model(Arc::clone(thermal_comfort_band()))),
                optional_key("Explicit default room comfort band; no temperature is invented."),
            )
            .field(
                "target_measurement_key",
                optional_text(),
                optional_key(
                    "Optional measurement channel with the room target [degC] the user set at \
                     the controller. While a fresh value (not older than target_max_age_seconds, \
                     between the absence minimum and 24 degC) exists, the occupied comfort band \
                     moves with it: target = value, minimum shifted by the same difference, \
                     maximum at least the target. Without a fresh value the configured comfort \
                     band applies unchanged.",
                ),
            )
            .field(
                "target_max_age_seconds",
                Type::Int,
                Field::default(14400)
                    .strict(true)
                    .ge(300)
                    .le(86400)
                    .description("Maximum age of the room target measurement [s]."),
            )
            .field(
                "unoccupied_comfort",
                Type::optional(Type::Model(Arc::clone(thermal_comfort_band()))),
                optional_key("Optional absence bounds; timing comes from runtime presence."),
            )
            .field(
                "absence_minimum_temperature_c",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(5).le(25).description(
                    "Optional: lowest room temperature while a REPORTED absence \
                     (presence.absences or the plan request) runs; always respected. Null uses \
                     unoccupied_comfort when configured, else 14 degrees. Does not change \
                     learned reductions.",
                ),
            )
            .field(
                "allow_warm_coasting",
                Type::Bool,
                Field::default(false).strict(true).description(
                    "Explicitly permit occupied-range warmth during absence, retaining the \
                     absence minimum and target. False keeps the configured absence upper bound \
                     hard.",
                ),
            )
            .field(
                "distribution_measurements",
                Type::Model(Arc::clone(thermal_distribution_measurement_bindings())),
                Field::try_factory("ThermalDistributionMeasurementBindings", || {
                    default_instance(thermal_distribution_measurement_bindings())
                }),
            )
            .field(
                "distribution_observer",
                Type::optional(Type::Model(Arc::clone(
                    thermal_distribution_observer_settings(),
                ))),
                optional_key("Not used yet: the setting has no effect.")
                    .json_schema_extra(unused()),
            )
            .field(
                "distribution",
                Type::optional(Type::annotated(
                    thermal_distribution_settings(),
                    vec![Meta::Discriminator("kind".to_owned())],
                )),
                Field::default(Value::None),
            )
            .field_validator(
                &[
                    "zone_id",
                    "room_temperature_measurement_key",
                    "presence_measurement_key",
                    "presence_area_id",
                    "model_reference",
                    "outdoor_temperature_measurement_key",
                ],
                "require_nonblank_identifiers",
                nonblank("Thermal identifiers must not be blank"),
            )
            .model_validator(
                "require_enabled_zone_inputs",
                model_after(require_enabled_zone_inputs),
            )
            .build()
    })
}

/// `ThermalCommonSettings.reject_boolean_durations` (mode before).
fn reject_boolean_durations() -> FieldValidatorFn {
    FieldValidatorFn::Before(Arc::new(
        |value: &Value, _: &Info| -> std::result::Result<Value, FnError> {
            if matches!(value, Value::Bool(_)) {
                return Err(FnError::Value(
                    "Thermal durations must be positive numbers of seconds".to_owned(),
                ));
            }
            Ok(value.clone())
        },
    ))
}

/// `ThermalCommonSettings.validate_zone_ids` (mode before): the zone id of a dict entry
/// defaults to its key and must equal it, on a copy.
fn validate_zone_ids() -> FieldValidatorFn {
    FieldValidatorFn::Before(Arc::new(
        |value: &Value, _: &Info| -> std::result::Result<Value, FnError> {
            let Value::Dict(zones) = value else {
                return Ok(value.clone());
            };
            let mut result = Dict::new();
            for (key, zone) in zones.iter() {
                if !matches!(key, Value::Str(_)) || blank(key) {
                    return Err(FnError::Value(
                        "Thermal zone map keys must be nonblank strings".to_owned(),
                    ));
                }
                let (zone, zone_id) = match zone {
                    Value::Dict(fields) => {
                        let mut fields = fields.clone();
                        let zone_id = match fields.get_str("zone_id") {
                            Some(zone_id) => zone_id.clone(),
                            None => {
                                fields.insert(Value::from("zone_id"), key.clone());
                                key.clone()
                            }
                        };
                        (Value::Dict(fields), zone_id)
                    }
                    zone if is_instance(zone, thermal_zone_settings()) => {
                        let zone_id = attribute(zone, "zone_id")
                            .map_err(|e| FnError::Other(raised(&e)))?
                            .clone();
                        (zone.clone(), zone_id)
                    }
                    zone => {
                        result.insert(key.clone(), zone.clone());
                        continue;
                    }
                };
                if !equals(&zone_id, key).map_err(|e| FnError::Other(raised(&e)))? {
                    return Err(FnError::Value(format!(
                        "zone_id {} must match map key {}",
                        zone_id.repr(),
                        key.repr()
                    )));
                }
                result.insert(key.clone(), zone);
            }
            Ok(Value::Dict(result))
        },
    ))
}

/// The exception of a port error, to propagate out of a validator.
fn raised(error: &Error) -> PyErrorValue {
    use eos_numeric::PyException;
    PyErrorValue {
        class: error.class_name().to_owned(),
        message: error.to_string(),
    }
}

/// `ThermalCommonSettings`: the optional thermal settings; live control remains reserved.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn thermal_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalCommonSettings")
            .config(forbid())
            .subclass_of(settings_base_model())
            .field(
                "mode",
                Type::Literal(vec![
                    Value::from("off"),
                    Value::from("shadow"),
                    Value::from("control"),
                ]),
                Field::default("off")
                    .description(
                        "Off preserves normal planning; shadow permits only the separate \
                         thermal API. Live control is not implemented.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "zones",
                Type::dict(Type::Str, Type::Model(Arc::clone(thermal_zone_settings()))),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .field(
                "tracking",
                Type::Model(Arc::clone(thermal_tracking_settings())),
                Field::try_factory("ThermalTrackingSettings", || {
                    default_instance(thermal_tracking_settings())
                })
                .description(
                    "Not used yet: the setting has no effect. Separate disabled-by-default \
                     room-target pilot; never executes the full plan.",
                )
                .json_schema_extra(unused()),
            )
            .field(
                "planning_time_limit_seconds",
                finite_number(),
                Field::default(60.0)
                    .gt(0)
                    .le(3600)
                    .description(
                        "Not used yet: the setting has no effect. Cooperative total optimization \
                         budget, including all thermal planning stages; not a hard process \
                         timeout or the native-data resolver duration.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "electric_power_block_seconds",
                Type::optional(Type::Int),
                Field::default(1800)
                    .strict(true)
                    .ge(900)
                    .multiple_of(900)
                    .description(
                        "Not used yet: the setting has no effect. Optional hard \
                         constant-electric-power blocks; null lets electricity follow the \
                         physical heat-pump map each slot. Not an actuator dwell time.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "solver_process_memory_limit_mb",
                Type::Int,
                Field::default(1024)
                    .strict(true)
                    .ge(128)
                    .le(8192)
                    .description(
                        "Not used yet: the setting has no effect. Isolated solver memory limit; \
                         Linux address-space cap plus sampled process-tree RSS.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "solver_process_grace_seconds",
                finite_number(),
                Field::default(5.0)
                    .gt(0)
                    .le(30)
                    .description(
                        "Not used yet: the setting has no effect. Startup/transport allowance \
                         beyond the cooperative planning budget; then kill worker.",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "pattern_polish_seconds",
                finite_number(),
                Field::default(0.0)
                    .ge(0)
                    .le(60)
                    .description(
                        "Not used yet: the setting has no effect. Seconds of the joint stage \
                         spent on exact local improvement of the heat-source on/off pattern \
                         (short pauses/bursts); 0 disables it (previous behaviour).",
                    )
                    .json_schema_extra(unused()),
            )
            .field(
                "plan_ttl_seconds",
                Type::Int,
                Field::default(1800).gt(0).description(
                    "Validity of the thermal plan from the start of a run in seconds. Must be \
                     longer than 'ems.interval' plus the duration of two runs, as the next plan \
                     is there at the end of the next run; otherwise there is no valid thermal \
                     plan for a part of the time.",
                ),
            )
            .field(
                "absence_delay_seconds",
                Type::Int,
                Field::default(1800)
                    .gt(0)
                    .description("Required continuous valid absence before an absence policy."),
            )
            .field(
                "measurement_max_age_seconds",
                Type::Int,
                Field::default(600).gt(0).description(
                    "Maximum age of the measurements of zones and heat sources [s]. A reading \
                     also counts this long in the room history, which has to be covered to 90 %. \
                     Set it to more than the time between two readings: an adapter reads once per \
                     energy management run (ems.interval).",
                ),
            )
            .field(
                "presence_max_age_seconds",
                Type::Int,
                Field::default(90).gt(0).description(
                    "Maximum age of valid presence data [s]. The planning uses the lower of this \
                     value and presence.sample_max_age_seconds.",
                ),
            )
            .field_validator(
                &[
                    "plan_ttl_seconds",
                    "absence_delay_seconds",
                    "measurement_max_age_seconds",
                    "presence_max_age_seconds",
                ],
                "reject_boolean_durations",
                reject_boolean_durations(),
            )
            .field_validator(&["zones"], "validate_zone_ids", validate_zone_ids())
            .build()
    })
}

/// What each measurement key measures (`"temperature"` or `"presence"`), in the order of a
/// Python dict; a key bound twice keeps its first.
pub type MeasurementQuantities = Vec<(String, &'static str)>;

/// `quantities.setdefault(key, quantity)`.
fn bind(quantities: &mut MeasurementQuantities, key: &str, quantity: &'static str) {
    if !quantities.iter().any(|(known, _)| known == key) {
        quantities.push((key.to_owned(), quantity));
    }
}

/// `ThermalZoneSettings.measurement_quantities`: what each measurement key of the zone
/// measures. The keys of the dict are `ThermalZoneSettings.measurement_keys`.
///
/// # Errors
///
/// The `AttributeError` of an instance without one of the fields.
pub fn zone_measurement_quantities(zone: &Value) -> Result<MeasurementQuantities> {
    let bindings = attribute(zone, "distribution_measurements")?;
    let mut quantities = MeasurementQuantities::new();
    for (owner, name, quantity) in [
        (zone, "room_temperature_measurement_key", "temperature"),
        (zone, "presence_measurement_key", "presence"),
        (zone, "outdoor_temperature_measurement_key", "temperature"),
        (zone, "target_measurement_key", "temperature"),
        (bindings, BINDING_KEYS[0], "temperature"),
        (bindings, BINDING_KEYS[1], "temperature"),
        (bindings, BINDING_KEYS[2], "temperature"),
        (bindings, BINDING_KEYS[3], "temperature"),
    ] {
        if let Some(key) = attribute(owner, name)?
            .as_str_like()
            .filter(|key| !key.is_empty())
        {
            bind(&mut quantities, key, quantity);
        }
    }
    Ok(quantities)
}

/// `ThermalCommonSettings.measurement_quantities`: what each measurement key of the zones
/// measures. The keys of the dict are `ThermalCommonSettings.measurement_keys`.
///
/// # Errors
///
/// The errors of [`zone_measurement_quantities`].
pub fn common_measurement_quantities(settings: &Value) -> Result<MeasurementQuantities> {
    let mut quantities = MeasurementQuantities::new();
    if let Value::Dict(zones) = attribute(settings, "zones")? {
        for (_, zone) in zones.iter() {
            for (key, quantity) in zone_measurement_quantities(zone)? {
                bind(&mut quantities, &key, quantity);
            }
        }
    }
    Ok(quantities)
}

/// `require_thermal_control_disabled(settings)`: ordinary planning stays electrical in
/// `off` and `shadow`; live thermal control is refused.
///
/// # Errors
///
/// `ValueError` for `mode == "control"`; the `AttributeError` of an instance without
/// `mode`.
pub fn require_thermal_control_disabled(settings: &Value) -> Result<()> {
    if equals(attribute(settings, "mode")?, &Value::from("control"))? {
        return Err(Error::value(
            "Live thermal control is not implemented; use thermal.mode=off or shadow",
        ));
    }
    Ok(())
}
