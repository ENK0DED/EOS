//! `devices/devices.py:DevicesCommonSettings`, the section `devices` of the configuration.
//!
//! Not part of `eos-devsettings` (which ports `devices/settings/`), so declared here from
//! the classes of that crate. `ResourceKey` and `ResourceRegistry` of the same module are
//! no settings and not ported.

use std::sync::Arc;

use eos_devsettings::batterysettings::as_vehicle;
use eos_devsettings::common::{str_dict, x_scope};
use eos_devsettings::formersettings::move_former_import_limit;
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value, try_py_eq};

use crate::base::{computed, settings_model};

/// `DEVICE_MAP_GROUPS`: the device collections whose ids `validate_device_ids` checks.
pub const DEVICE_COLLECTIONS: [&str; 5] = [
    "batteries",
    "electric_vehicles",
    "inverters",
    "home_appliances",
    "heat_sources",
];

/// The classes `DevicesCommonSettings` holds.
pub struct DeviceClasses<'a> {
    /// `BatteriesCommonSettings` (batteries and electric vehicles).
    pub battery: &'a Arc<ModelClass>,
    /// `InverterCommonSettings`.
    pub inverter: &'a Arc<ModelClass>,
    /// `HomeApplianceCommonSettings`.
    pub home_appliance: &'a Arc<ModelClass>,
    /// `HeatSourceSettings`.
    pub heat_source: &'a Arc<ModelClass>,
    /// `GridConnectionSettings`.
    pub grid_connection: &'a Arc<ModelClass>,
}

/// The `json_schema_extra` of a field: description, examples (where given) and the scope.
fn extra(description: &str, examples: Option<Value>) -> Value {
    let mut pairs = vec![("description", Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples", examples));
    }
    pairs.push(("x-scope", x_scope()));
    str_dict(pairs)
}

/// `{"description": ..., "examples": [1]}` with the scope, of the `max_*` fields.
fn max_extra(description: &str, example: i64) -> Value {
    extra(description, Some(Value::List(vec![Value::from(example)])))
}

/// An example device of the `examples` of a collection.
fn example(pairs: Vec<(&str, Value)>) -> Value {
    str_dict(pairs)
}

/// `DevicesCommonSettings.validate_device_ids` (before, the five collections): map keys and
/// device ids agree; a dict device gets its key as `device_id` (in a copy).
///
/// # Errors
///
/// `ValueError("device_id ... must match map key ...")`; the `AttributeError` of
/// `device.device_id` for a device that is neither a dict nor a model, which propagates.
fn validate_device_ids(value: &Value) -> Result<Value, FnError> {
    let Value::Dict(devices) = value else {
        return Ok(value.clone());
    };
    let device_id_key = Value::from("device_id");
    let mut result = Dict::new();
    for (key, device) in devices.iter() {
        let (device, device_id) = match device {
            Value::Dict(item) => {
                let mut item = item.clone();
                if item.get(&device_id_key).is_none() {
                    item.insert(device_id_key.clone(), key.clone());
                }
                let device_id = item.get(&device_id_key).cloned().unwrap_or(Value::None);
                (Value::Dict(item), device_id)
            }
            Value::Model(model) => match model.get("device_id") {
                Some(id) => (device.clone(), id.clone()),
                None => return Err(no_device_id(device)),
            },
            other => return Err(no_device_id(other)),
        };
        if !try_py_eq(&device_id, key).map_err(FnError::Other)? {
            return Err(FnError::Value(format!(
                "device_id {} must match map key {}",
                device_id.repr(),
                key.repr()
            )));
        }
        result.insert(key.clone(), device);
    }
    Ok(Value::Dict(result))
}

/// `AttributeError: '<type>' object has no attribute 'device_id'`.
fn no_device_id(value: &Value) -> FnError {
    FnError::Other(PyErrorValue {
        class: "AttributeError".to_owned(),
        message: format!(
            "'{}' object has no attribute 'device_id'",
            value.type_name()
        ),
    })
}

/// `DevicesCommonSettings._move_former_import_limit` (model, before).
fn move_import_limit(value: &Value) -> Result<Value, FnError> {
    let Value::Dict(devices) = value else {
        return Ok(value.clone());
    };
    match move_former_import_limit(devices) {
        Ok(Some(moved)) => Ok(Value::Dict(moved)),
        Ok(None) => Ok(value.clone()),
        Err(error) => Err(crate::base::raised(PyErrorValue {
            class: error.class.to_string(),
            message: error.message,
        })),
    }
}

/// `DevicesCommonSettings._default_vehicle_profile` (after): each vehicle as
/// [`as_vehicle`](eos_devsettings::batterysettings::as_vehicle), which chooses the profile of
/// an AC charger only without an explicit one.
fn default_vehicle_profile(value: &Value) -> Value {
    let Value::Dict(vehicles) = value else {
        return value.clone();
    };
    let mut result = Dict::new();
    for (key, vehicle) in vehicles.iter() {
        let vehicle = match vehicle {
            Value::Model(vehicle) => Value::Model(Box::new(as_vehicle(vehicle))),
            other => other.clone(),
        };
        result.insert(key.clone(), vehicle);
    }
    Value::Dict(result)
}

/// `DevicesCommonSettings.measurement_keys`: the keys of the batteries, electric vehicles,
/// inverters, home appliances and heat sources, in that order.
fn measurement_keys(model: &ModelInstance) -> Result<Value, PyErrorValue> {
    let mut keys = Vec::new();
    for group in [
        "batteries",
        "electric_vehicles",
        "inverters",
        "home_appliances",
    ] {
        let Some(Value::Dict(devices)) = model.get(group) else {
            continue;
        };
        for (_, device) in devices.iter() {
            let Value::Model(device) = device else {
                continue;
            };
            match computed(device, "measurement_keys")? {
                Value::List(items) => keys.extend(items),
                Value::None => {}
                other => keys.push(other),
            }
        }
    }
    if let Some(Value::Dict(sources)) = model.get("heat_sources") {
        for (_, source) in sources.iter() {
            if let Value::Model(source) = source {
                keys.extend(
                    eos_devsettings::heatsourcesettings::measurement_keys(source)
                        .into_iter()
                        .map(Value::from),
                );
            }
        }
    }
    Ok(Value::List(keys))
}

/// `class DevicesCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn devices_common_settings(classes: &DeviceClasses<'_>) -> Arc<ModelClass> {
    let battery = Type::Model(Arc::clone(classes.battery));
    let devices_of = |class: &Arc<ModelClass>| {
        Type::optional(Type::dict(Type::Str, Type::Model(Arc::clone(class))))
    };
    settings_model(
        "DevicesCommonSettings",
        "akkudoktoreos.devices.devices",
        "Configuration for all controllable devices in the simulation.\n\nEvery device \
         collection is a ``dict[str, <Settings>]`` keyed by\n``device_id``.  This makes config \
         paths stable regardless of\ndeclaration order and lets each device settings class \
         build its own\nconfig path from ``self.device_id`` without needing an external \
         index.",
    )
    .field(
        "batteries",
        Type::optional(Type::dict(Type::Str, battery.clone())),
        Field::default(Value::None).json_schema_extra(extra(
            "Stationary battery storage devices, keyed by device_id.",
            Some(Value::List(vec![str_dict(vec![(
                "bat0",
                example(vec![
                    ("device_id", Value::from("bat0")),
                    (
                        "profile_adjustment",
                        str_dict(vec![("nominal_capacity_wh", Value::from(8000))]),
                    ),
                ]),
            )])])),
        )),
    )
    .field(
        "max_batteries",
        Type::optional(Type::Int),
        Field::default(Value::None)
            .ge(0)
            .json_schema_extra(max_extra("Maximum number of batteries allowed.", 1)),
    )
    .field(
        "electric_vehicles",
        Type::optional(Type::dict(Type::Str, battery)),
        Field::default(Value::None).json_schema_extra(extra(
            "Electric vehicle battery packs, keyed by device_id.",
            Some(Value::List(vec![str_dict(vec![(
                "ev0",
                example(vec![
                    ("device_id", Value::from("ev0")),
                    (
                        "profile_adjustment",
                        str_dict(vec![("nominal_capacity_wh", Value::from(60000))]),
                    ),
                ]),
            )])])),
        )),
    )
    .field(
        "max_electric_vehicles",
        Type::optional(Type::Int),
        Field::default(Value::None)
            .ge(0)
            .json_schema_extra(max_extra("Maximum number of EVs allowed.", 1)),
    )
    .field(
        "inverters",
        devices_of(classes.inverter),
        Field::default(Value::None).json_schema_extra(extra(
            "Inverter devices, keyed by device_id.",
            Some(Value::List(vec![Value::Dict(Dict::new())])),
        )),
    )
    .field(
        "max_inverters",
        Type::optional(Type::Int),
        Field::default(Value::None)
            .ge(0)
            .json_schema_extra(max_extra("Maximum number of inverters allowed.", 1)),
    )
    .field(
        "home_appliances",
        Type::dict(Type::Str, Type::Model(Arc::clone(classes.home_appliance))),
        Field::factory("dict", || Value::Dict(Dict::new())).json_schema_extra(extra(
            "Shiftable home appliance devices, keyed by device_id.",
            Some(Value::List(vec![str_dict(vec![(
                "dishwasher",
                example(vec![
                    ("device_id", Value::from("dishwasher")),
                    ("consumption_wh", Value::from(1500)),
                    ("duration_h", Value::Float(2.0)),
                ]),
            )])])),
        )),
    )
    .field(
        "max_home_appliances",
        Type::optional(Type::Int),
        Field::default(Value::None)
            .ge(0)
            .json_schema_extra(max_extra("Maximum number of home appliances allowed.", 3)),
    )
    .field(
        "heat_sources",
        Type::dict(Type::Str, Type::Model(Arc::clone(classes.heat_source))),
        Field::factory("dict", || Value::Dict(Dict::new())).json_schema_extra(str_dict(vec![
            (
                "description",
                Value::from(
                    "Heat sources keyed by device_id. The device by device optimizer plans each \
                     enabled heat source with a thermal zone as a device; nothing is actuated.",
                ),
            ),
            ("x-scope", x_scope()),
        ])),
    )
    .field(
        "grid_connection",
        Type::Model(Arc::clone(classes.grid_connection)),
        {
            let grid = Arc::clone(classes.grid_connection);
            Field::try_factory("GridConnectionSettings", move || {
                crate::base::new_instance(&grid)
            })
        }
        .json_schema_extra(str_dict(vec![
            ("x-scope", x_scope()),
            (
                "description",
                Value::from("Limits of the grid connection point of the installation."),
            ),
            (
                "examples",
                Value::List(vec![str_dict(vec![
                    ("import_limit_w", Value::from(11000)),
                    ("export_limit_w", Value::from(7000)),
                ])]),
            ),
        ])),
    )
    .model_validator(
        "_move_former_import_limit",
        ModelValidatorFn::Before(Arc::new(|value, _| move_import_limit(value))),
    )
    .field_validator(
        &DEVICE_COLLECTIONS,
        "validate_device_ids",
        FieldValidatorFn::Before(Arc::new(|value, _| validate_device_ids(value))),
    )
    .field_validator(
        &["electric_vehicles"],
        "_default_vehicle_profile",
        FieldValidatorFn::After(Arc::new(|value, _| Ok(default_vehicle_profile(value)))),
    )
    .try_computed_field(
        "measurement_keys",
        Type::list(Type::Str),
        Some("All measurement keys across all configured devices."),
        measurement_keys,
    )
    .build()
}

/// `DevicesCommonSettings.devices_using_profile(kind, name)`: the ids of the batteries,
/// electric vehicles and inverters whose settings use the profile, in configuration order.
///
/// # Errors
///
/// What `uses_profile` raises (see `eos-devsettings`).
pub fn devices_using_profile(
    devices: &ModelInstance,
    uses_profile: &dyn Fn(&ModelInstance, &str, &str) -> Result<bool, PyErrorValue>,
    kind: &str,
    name: &str,
) -> Result<Vec<String>, PyErrorValue> {
    let mut ids = Vec::new();
    for group in ["batteries", "electric_vehicles", "inverters"] {
        let Some(Value::Dict(items)) = devices.get(group) else {
            continue;
        };
        for (_, device) in items.iter() {
            if let Value::Model(device) = device
                && uses_profile(device, kind, name)?
            {
                ids.push(device.get("device_id").map(Value::str).unwrap_or_default());
            }
        }
    }
    Ok(ids)
}
