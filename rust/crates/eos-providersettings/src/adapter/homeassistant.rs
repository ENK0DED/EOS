//! `akkudoktoreos/adapter/homeassistant.py`: the Home Assistant adapter settings.

use std::sync::Arc;

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value};

use crate::base::{
    home_assistant_access_fields, schema_extra, settings_base_model, str_dict, str_list,
};
use crate::seams::HomeAssistantRuntime;

/// `HOMEASSISTANT_ENTITY_ID_PREFIX`: the prefix of the entity ids EOS writes.
pub const HOMEASSISTANT_ENTITY_ID_PREFIX: &str = "sensor.eos_";

/// `Optional[list[str]]`.
fn optional_strs() -> Type {
    Type::optional(Type::list(Type::Str))
}

/// `Optional[dict[str, str]]`.
fn optional_str_dict() -> Type {
    Type::optional(Type::dict(Type::Str, Type::Str))
}

/// A field `Field(default=None, json_schema_extra={"description": ..., "examples": ...})`.
fn none_field(description: &str, examples: Vec<Value>) -> Field {
    Field::default(Value::None).json_schema_extra(schema_extra(description, Some(examples)))
}

/// The after validator of an entity id list: every id starts with the prefix.
///
/// ```python
/// for entity_id in value:
///     if not entity_id.startswith(HOMEASSISTANT_ENTITY_ID_PREFIX):
///         raise ValueError(f"Invalid {what} entity id '{entity_id}': prefix "
///                          f"'{HOMEASSISTANT_ENTITY_ID_PREFIX}' expected.")
/// ```
fn prefix_validator(what: &'static str) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(move |value, _| {
        if let Value::List(entity_ids) = value {
            for entity_id in entity_ids {
                let Value::Str(entity_id) = entity_id else {
                    continue;
                };
                if !entity_id.starts_with(HOMEASSISTANT_ENTITY_ID_PREFIX) {
                    return Err(FnError::Value(format!(
                        "Invalid {what} entity id '{entity_id}': prefix \
                         '{HOMEASSISTANT_ENTITY_ID_PREFIX}' expected."
                    )));
                }
            }
        }
        Ok(value.clone())
    }))
}

/// A list of strs as a value.
fn strs_value(items: Result<Vec<String>, PyErrorValue>) -> Result<Value, PyErrorValue> {
    Ok(Value::List(items?.into_iter().map(Value::Str).collect()))
}

/// `homeassistant.py:HomeAssistantAdapterCommonSettings`.
#[must_use]
pub fn home_assistant_adapter_common_settings(
    runtime: &Arc<dyn HomeAssistantRuntime>,
) -> Arc<ModelClass> {
    let (entity_ids, solution_ids, instruction_ids) = (
        Arc::clone(runtime),
        Arc::clone(runtime),
        Arc::clone(runtime),
    );
    home_assistant_access_fields(settings_base_model(
        "HomeAssistantAdapterCommonSettings",
        "akkudoktoreos.adapter.homeassistant",
        "Common settings for the home assistant adapter.",
    ))
    .field(
        "config_entity_ids",
        optional_str_dict(),
        none_field(
            "Mapping of EOS config keys to Home Assistant entity IDs.\nThe config key has \
             to be given by a ‘/’-separated path\ne.g. \
             devices/batteries/battery1/profile_adjustment/nominal_capacity_wh\nDevices are \
             addressed by their device_id. The setting must exist.",
            vec![str_dict(vec![(
                "devices/batteries/battery1/profile_adjustment/nominal_capacity_wh",
                Value::from("sensor.battery1_capacity"),
            )])],
        ),
    )
    .field(
        "load_emr_entity_ids",
        optional_strs(),
        none_field(
            "Entity ID(s) of load energy meter readings [kWh]",
            vec![
                str_list(&["sensor.load_energy_total_kwh"]),
                str_list(&["sensor.load_emr1_kwh", "sensor.load_emr2_kwh"]),
            ],
        ),
    )
    .field(
        "grid_export_emr_entity_ids",
        optional_strs(),
        none_field(
            "Entity ID(s) of export to grid energy meter readings [kWh]",
            vec![str_list(&["sensor.grid_export_energy_total_kwh"])],
        ),
    )
    .field(
        "grid_import_emr_entity_ids",
        optional_strs(),
        none_field(
            "Entity ID(s) of import from grid energy meter readings [kWh]",
            vec![str_list(&["sensor.grid_import_energy_total_kwh"])],
        ),
    )
    .field(
        "pv_production_emr_entity_ids",
        optional_strs(),
        none_field(
            "Entity ID(s) of PV production energy meter readings [kWh]",
            vec![
                str_list(&["sensor.pv_energy_total_kwh"]),
                str_list(&["sensor.pv_emr1_kwh", "sensor.pv_emr2_kwh"]),
            ],
        ),
    )
    .field(
        "device_measurement_entity_ids",
        optional_str_dict(),
        none_field(
            "Mapping of EOS device measurement keys to Home Assistant entity IDs. \
             Registered keys such as 'battery1-soc-factor' are accepted; legacy underscore \
             spellings are resolved when they uniquely match a registered key.",
            vec![str_dict(vec![
                ("ev11-soc-factor", Value::from("sensor.ev11_soc_factor")),
                (
                    "battery1-soc-factor",
                    Value::from("sensor.battery1_soc_factor"),
                ),
            ])],
        ),
    )
    .field(
        "device_instruction_entity_ids",
        optional_strs(),
        none_field(
            "Entity IDs for device (resource) instructions to be updated by EOS.\nThe \
             device ids (resource ids) have to be prepended by 'sensor.eos_' to build the \
             entity_id.\nE.g. The instruction for device id 'battery1' becomes the \
             entity_id 'sensor.eos_battery1'.",
            vec![str_list(&["sensor.eos_battery1"])],
        ),
    )
    .field(
        "solution_entity_ids",
        optional_strs(),
        none_field(
            "Entity IDs for optimization solution keys to be updated by EOS.\nThe solution \
             keys have to be prepended by 'sensor.eos_' to build the entity_id.\nE.g. \
             solution key 'battery1_idle_op_mode' becomes the entity_id \
             'sensor.eos_battery1_idle_op_mode'.",
            vec![str_list(&["sensor.eos_battery1_idle_mode_mode"])],
        ),
    )
    .field_validator(
        &["solution_entity_ids"],
        "validate_solution_entity_ids",
        prefix_validator("optimization solution"),
    )
    .field_validator(
        &["device_instruction_entity_ids"],
        "validate_device_instruction_entity_ids",
        prefix_validator("instruction"),
    )
    .try_computed_field(
        "homeassistant_entity_ids",
        Type::list(Type::Str),
        Some("Entity IDs available at Home Assistant."),
        move |settings| {
            let text = |name: &str| match settings.get(name) {
                Some(Value::Str(text)) => Some(text.as_str()),
                _ => None,
            };
            strs_value(entity_ids.homeassistant_entity_ids(text("base_url"), text("token")))
        },
    )
    .try_computed_field(
        "eos_solution_entity_ids",
        Type::list(Type::Str),
        Some("Entity IDs for optimization solution available at EOS."),
        move |_| strs_value(solution_ids.eos_solution_entity_ids()),
    )
    .try_computed_field(
        "eos_device_instruction_entity_ids",
        Type::list(Type::Str),
        Some("Entity IDs for energy management instructions available at EOS."),
        move |_| strs_value(instruction_ids.eos_device_instruction_entity_ids()),
    )
    .build()
}
