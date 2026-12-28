//! `devices/settings/formersettings.py`: compatibility with the device settings from before
//! device profiles.
//!
//! The functions convert the former fields of the configuration file, the environment and
//! the clients, on the raw settings (Python dicts, here [`Dict`]). The current device
//! settings (`devices/devices.py:DevicesCommonSettings`, not part of this package) are an
//! argument, see [`CurrentDevices`]; `uses_direct_marketing` takes the attribute
//! `direct_marketing_enabled` of the current feed-in tariff instead of the tariff.
//!
//! Python iterates the device collections in the order of a set
//! (`FORMER_FIELDS.keys() & devices.keys()`), which depends on the hash seed of the process;
//! the order decides which error is raised when several collections hold one. The port
//! builds the intersection as CPython does and iterates it in the order of a set of str
//! with `PYTHONHASHSEED=0`, the seed of the recorder (`former_groups`, `pyset::StrSet`);
//! the cases with two and three failing collections record that order.
//!
//! The environment hands a curve as JSON text, which Python reads with `json.loads`; the
//! port reads it with [`crate::pyjson::loads`], a port of CPython's scanner: the same
//! values, the messages and positions of `json.JSONDecodeError`, the `RecursionError`
//! beyond its depth limit.

use std::fmt;

use eos_pydantic::serialize::{DumpOptions, model_dump};
use eos_pydantic::value::{
    CompareOp, Dict, ModelInstance, PyErrorValue, Value, py_eq, try_py_compare, try_py_eq,
};

use crate::common::{DeepDict, DeepValue, drop_deep, set_item};

/// `LEGACY_BATTERY_PROFILE`: the battery profile without limits of its own, as before
/// battery profiles.
pub const LEGACY_BATTERY_PROFILE: &str = "legacy-flat";

/// `LEGACY_INVERTER_PROFILE`: the inverter profile without standby power, as before device
/// profiles.
pub const LEGACY_INVERTER_PROFILE: &str = "legacy-flat";

/// `FORMER_IMPORT_LIMIT`: the inverter field of PR #1531, the import limit of the grid
/// connection now.
pub const FORMER_IMPORT_LIMIT: &str = "max_grid_import_power_w";

/// `PROFILE_KEYS`.
pub const PROFILE_KEYS: [&str; 3] = ["battery_profile", "inverter_profile", "profile_adjustment"];

/// `FORMER_VERSIONS`: released configuration versions with the flat device model.
pub const FORMER_VERSIONS: [&str; 5] = ["0.2.0", "0.3.0", "0.4.0rc1", "0.4.0rc2", "0.4.0rc3"];

/// The device collections of `FORMER_FIELDS`, in its order.
pub const FORMER_GROUPS: [&str; 3] = ["batteries", "electric_vehicles", "inverters"];

/// A former default of `FORMER_FIELDS`.
#[derive(Debug, Clone, Copy)]
enum Former {
    None,
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Former {
    fn value(self) -> Value {
        match self {
            Self::None => Value::None,
            Self::Int(int) => Value::from(int),
            Self::Float(float) => Value::Float(float),
            Self::Bool(flag) => Value::Bool(flag),
        }
    }
}

/// An entry of `FORMER_FIELDS`: former field, field of the profile adjustment and former
/// default.
type FormerField = (&'static str, &'static str, Former);

/// `_BATTERY_FIELDS`.
const BATTERY_FIELDS: [FormerField; 4] = [
    ("capacity_wh", "nominal_capacity_wh", Former::Int(8000)),
    (
        "max_charge_power_w",
        "max_charge_power_w",
        Former::Float(5000.0),
    ),
    (
        "charging_efficiency",
        "charge_efficiency",
        Former::Float(0.88),
    ),
    (
        "discharging_efficiency",
        "discharge_efficiency",
        Former::Float(0.88),
    ),
];

/// `FORMER_FIELDS["inverters"]`.
const INVERTER_FIELDS: [FormerField; 6] = [
    ("max_power_w", "nominal_power_w", Former::None),
    (
        "max_ac_charge_power_w",
        "max_ac_charge_power_w",
        Former::None,
    ),
    (
        "ac_to_dc_efficiency",
        "ac_to_dc_efficiency",
        Former::Float(1.0),
    ),
    (
        "dc_to_ac_efficiency",
        "dc_to_ac_efficiency",
        Former::Float(1.0),
    ),
    (
        "dc_to_ac_efficiency_curve",
        "dc_to_ac_efficiency_curve",
        Former::None,
    ),
    (
        "ac_charge_limits_total_charge",
        "ac_charge_limits_total_charge",
        Former::Bool(false),
    ),
];

/// `FORMER_FIELDS.get(group)`.
fn former_fields(group: &str) -> Option<&'static [FormerField]> {
    match group {
        "batteries" | "electric_vehicles" => Some(&BATTERY_FIELDS),
        "inverters" => Some(&INVERTER_FIELDS),
        _ => None,
    }
}

/// The former fields of a device collection, in the order of `FORMER_FIELDS`: none for a
/// collection without former fields.
#[must_use]
pub fn former_field_names(group: &str) -> Vec<&'static str> {
    former_fields(group)
        .map(|fields| fields.iter().map(|(name, _, _)| *name).collect())
        .unwrap_or_default()
}

/// An exception of the conversion: its class and `str(exception)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormerError {
    /// The class name (`ValueError`).
    pub class: String,
    /// `str(exception)`.
    pub message: String,
}

impl FormerError {
    fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.to_owned(),
            message: message.into(),
        }
    }

    fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `AttributeError` of `value.get`.
    fn no_get(value: &Value) -> Self {
        Self::new(
            "AttributeError",
            format!("'{}' object has no attribute 'get'", value.type_name()),
        )
    }
}

impl fmt::Display for FormerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FormerError {}

impl eos_numeric::PyException for FormerError {
    fn class_name(&self) -> &'static str {
        match self.class.as_str() {
            "PydanticSerializationError" => "PydanticSerializationError",
            class => crate::common::static_class(class),
        }
    }
}

impl From<PyErrorValue> for FormerError {
    fn from(error: PyErrorValue) -> Self {
        Self {
            class: error.class,
            message: error.message,
        }
    }
}

/// The current device settings, `DevicesCommonSettings` of `devices/devices.py`.
pub trait CurrentDevices {
    /// `(getattr(current, group) or {}).get(key)`: the validated settings of a device
    /// (`BatteriesCommonSettings` or `InverterCommonSettings`), `None` if there is none.
    fn device(&self, group: &str, key: &str) -> Option<&ModelInstance>;

    /// `current.grid_connection`: the validated `GridConnectionSettings`.
    fn grid_connection(&self) -> &Value;
}

/// `bool(value)` of Python for the values of the settings.
fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(flag) => *flag,
        Value::Int(int) => !int.is_zero(),
        Value::Float(float) => *float != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::Bytes(bytes) => !bytes.is_empty(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            !items.is_empty()
        }
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// `dict.get(key)` for a str key.
fn get<'a>(dict: &'a Dict, key: &str) -> &'a Value {
    dict.get_str(key).unwrap_or(&Value::None)
}

/// `key in dict` for a str key.
fn holds(dict: &Dict, key: &str) -> bool {
    dict.get_str(key).is_some()
}

/// `{**dict, key: value}`.
///
/// The other keys and values are copied, the value of `key` is not copied.
fn with(dict: &Dict, key: &str, value: Value) -> Dict {
    let key = Value::from(key);
    let mut value = Some(value);
    let mut copy = Dict::new();
    for (existing, item) in dict.iter() {
        match value.take() {
            Some(new) if py_eq(existing, &key) => copy.insert(existing.clone(), new),
            other => {
                value = other;
                copy.insert(existing.clone(), item.clone());
            }
        }
    }
    if let Some(value) = value {
        copy.insert(key, value);
    }
    copy
}

/// Whether a value is unhashable as a dict key.
fn unhashable(value: &Value) -> bool {
    match value {
        Value::List(_) | Value::Dict(_) | Value::Set(_) => true,
        Value::Tuple(items) => items.iter().any(unhashable),
        _ => false,
    }
}

/// `dict(value)` of Python for the values of the settings (JSON values and dicts).
fn py_dict(value: &Value) -> Result<Dict, FormerError> {
    match value {
        Value::Dict(dict) => Ok(dict.clone()),
        Value::Str(text) if text.is_empty() => Ok(Dict::new()),
        Value::Str(_) => Err(FormerError::value(
            "dictionary update sequence element #0 has length 1; 2 is required",
        )),
        Value::List(items) | Value::Tuple(items) => {
            let mut dict = DeepDict::new(Dict::new());
            for (index, item) in items.iter().enumerate() {
                let owned: Vec<Value>;
                let pair: &[Value] = match item {
                    Value::List(pair) | Value::Tuple(pair) => pair,
                    Value::Str(text) => {
                        owned = text
                            .chars()
                            .map(|character| Value::from(character.to_string()))
                            .collect();
                        &owned
                    }
                    Value::Dict(keys) => {
                        owned = keys.iter().map(|(key, _)| key.clone()).collect();
                        &owned
                    }
                    _ => {
                        return Err(FormerError::new(
                            "TypeError",
                            format!(
                                "cannot convert dictionary update sequence element #{index} to a \
                                 sequence"
                            ),
                        ));
                    }
                };
                let [key, value] = pair else {
                    return Err(FormerError::value(format!(
                        "dictionary update sequence element #{index} has length {}; 2 is \
                         required",
                        pair.len()
                    )));
                };
                if unhashable(key) {
                    return Err(FormerError::new(
                        "TypeError",
                        format!("unhashable type: '{}'", key.type_name()),
                    ));
                }
                dict.insert(key.clone(), value.clone());
            }
            Ok(dict.into_inner())
        }
        other => Err(FormerError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// `float(value)` of Python for the values of the settings.
fn py_float(value: &Value) -> Result<f64, FormerError> {
    match value {
        Value::Float(float) => Ok(*float),
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(int) => int
            .to_f64()
            .ok_or_else(|| FormerError::new("OverflowError", "int too large to convert to float")),
        Value::Str(text) => {
            eos_pvlib::pystr::float(text).map_err(|error| FormerError::value(error.to_string()))
        }
        other => Err(FormerError::new(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `min(values)` of Python: a later value replaces the minimum only if it is smaller.
fn py_min(values: &[f64]) -> Option<f64> {
    let (first, rest) = values.split_first()?;
    Some(rest.iter().fold(
        *first,
        |minimum, value| if *value < minimum { *value } else { minimum },
    ))
}

/// `model.model_dump(exclude_unset=True)`.
fn dump_set(model: &Value) -> Result<Dict, FormerError> {
    let options = DumpOptions {
        exclude_unset: true,
        ..DumpOptions::default()
    };
    match model_dump(model, &options) {
        Ok(Value::Dict(dict)) => Ok(dict),
        Ok(other) => Err(FormerError::new(
            "TypeError",
            format!("'{}' object is not a mapping", other.type_name()),
        )),
        Err(error) => Err(FormerError::new(error.class, error.message)),
    }
}

/// `is_former_version`: whether the settings name a version before device profiles in
/// `general.version`.
#[must_use]
pub fn is_former_version(settings: &Value) -> bool {
    let Value::Dict(settings) = settings else {
        return false;
    };
    match get(settings, "general") {
        Value::Dict(general) => FORMER_VERSIONS.contains(&get(general, "version").str().as_str()),
        _ => false,
    }
}

/// `uses_direct_marketing`: whether the settings use direct marketing, else whether the
/// current tariff does. `current` is `current.direct_marketing_enabled`, `None` without a
/// current tariff or without the attribute.
#[must_use]
pub fn uses_direct_marketing(settings: &Value, current: Option<&Value>) -> bool {
    if let Value::Dict(settings) = settings
        && let Value::Dict(tariff) = get(settings, "feedintariff")
        && let Some(value) = tariff.get_str("direct_marketing_enabled")
    {
        return matches!(value, Value::Bool(true));
    }
    matches!(current, Some(Value::Bool(true)))
}

/// `has_former_fields`: whether the settings of a device hold a former field.
#[must_use]
pub fn has_former_fields(group: &str, item: &Value) -> bool {
    match item {
        Value::Dict(item) => has_former_fields_in(group, item),
        _ => false,
    }
}

/// [`has_former_fields`] of a dict.
fn has_former_fields_in(group: &str, item: &Dict) -> bool {
    former_field_names(group)
        .into_iter()
        .any(|name| holds(item, name))
}

/// `convert_former_device`: the settings of a device with the former fields converted.
///
/// `complete` states that these are all settings of a device without a device profile: the
/// former defaults then apply to the fields left out.
///
/// # Errors
///
/// `KeyError` for a collection without former fields, `ValueError` for an empty value or a
/// value the profile adjustment contradicts, the error of `dict()` for a profile adjustment
/// that is no mapping.
pub fn convert_former_device(
    group: &str,
    item: &Dict,
    complete: bool,
    direct_marketing: bool,
) -> Result<Dict, FormerError> {
    let fields = former_fields(group)
        .ok_or_else(|| FormerError::new("KeyError", Value::from(group).repr()))?;
    let is_former = |key: &Value| matches!(key, Value::Str(key) if fields.iter().any(|(name, _, _)| name == key));
    let adjustment_key = Value::from("profile_adjustment");
    let mut device = DeepDict::new(Dict::new());
    for (key, value) in item.iter() {
        if py_eq(key, &adjustment_key) {
            // Replaced below in its place: the given adjustment is copied once, by `dict()`.
            device.insert(key.clone(), Value::None);
        } else if !is_former(key) {
            device.insert(key.clone(), value.clone());
        }
    }
    let mut values: Vec<(&FormerField, DeepValue)> = Vec::new();
    for field in fields {
        if complete {
            values.push((field, DeepValue(field.2.value())));
        }
    }
    for field in fields {
        if let Some(value) = item.get_str(field.0) {
            match values
                .iter_mut()
                .find(|(existing, _)| existing.0 == field.0)
            {
                Some(entry) => entry.1 = DeepValue(value.clone()),
                None => values.push((field, DeepValue(value.clone()))),
            }
        }
    }
    if complete && group == "inverters" {
        // Before device profiles the load forecast was the only source of idle load.
        device.insert(
            Value::from("inverter_profile"),
            Value::from(LEGACY_INVERTER_PROFILE),
        );
    } else if complete {
        device.insert(
            Value::from("battery_profile"),
            Value::from(LEGACY_BATTERY_PROFILE),
        );
        if group == "batteries" && direct_marketing && !holds(&device, "pv_charge_switchable") {
            device.insert(Value::from("pv_charge_switchable"), Value::Bool(true));
        }
        let capacity = values
            .iter()
            .find(|(field, _)| field.0 == "capacity_wh")
            .map(|(_, value)| value.0.clone())
            .unwrap_or(Value::None);
        if let Some(entry) = values
            .iter_mut()
            .find(|(field, _)| field.0 == "max_charge_power_w")
            && matches!(entry.1.0, Value::None)
        {
            entry.1 = DeepValue(capacity); // as no limit before
        } else {
            drop_deep(capacity);
        }
    }
    let given = get(item, "profile_adjustment");
    let mut adjustment = DeepDict::new(if truthy(given) {
        py_dict(given)?
    } else {
        Dict::new()
    });
    for ((name, target_field, default), value) in &values {
        let value = &value.0;
        if matches!(value, Value::None) && !matches!(default, Former::None) {
            return Err(FormerError::value(format!("'{name}' must not be empty.")));
        }
        // The charge power of a battery also limited discharging.
        let targets: &[&str] = if *name == "max_charge_power_w" {
            &[target_field, "max_discharge_power_w"]
        } else {
            &[target_field]
        };
        for target in targets {
            let differs = match adjustment.get_str(target) {
                Some(present) => !try_py_eq(present, value)?,
                None => {
                    adjustment.insert(Value::from(*target), value.clone());
                    // `setdefault` returns the value itself, and Python compares a container
                    // with itself by identity of its items: only a bare NaN differs.
                    matches!(value, Value::Float(float) if float.is_nan())
                }
            };
            if differs {
                return Err(FormerError::value(format!(
                    "'{name}' contradicts 'profile_adjustment.{target}'."
                )));
            }
        }
    }
    device.insert(adjustment_key, Value::Dict(adjustment.into_inner()));
    Ok(device.into_inner())
}

/// The settings of an inverter without the former import limit.
fn rest(item: &Value) -> Value {
    let Value::Dict(item) = item else {
        return item.clone();
    };
    let mut kept = Dict::new();
    for (key, value) in item.iter() {
        if !matches!(key, Value::Str(key) if key == FORMER_IMPORT_LIMIT) {
            kept.insert(key.clone(), value.clone());
        }
    }
    Value::Dict(kept)
}

/// `move_former_import_limit`: the device settings with the lowest import limit as the one
/// of the grid connection. `None` stands for the unchanged settings: Python returns the
/// same object, which `convert_client_devices` tells by identity.
///
/// # Errors
///
/// `ValueError` if a former limit is no number above 0; the `OverflowError` of `float()`, the
/// error of `float()` or `dict()` for a grid connection that is none.
pub fn move_former_import_limit(devices: &Dict) -> Result<Option<Dict>, FormerError> {
    let inverters = get(devices, "inverters");
    let items: Vec<&Value> = match inverters {
        Value::Dict(inverters) => inverters.iter().map(|(_, item)| item).collect(),
        Value::List(items) => items.iter().collect(),
        _ => return Ok(None),
    };
    let former: Vec<&Value> = items
        .iter()
        .filter_map(|item| match item {
            Value::Dict(item) => item.get_str(FORMER_IMPORT_LIMIT),
            _ => None,
        })
        .collect();
    if former.is_empty() {
        return Ok(None);
    }
    let rested = match inverters {
        Value::Dict(inverters) => {
            let mut rested = Dict::new();
            for (key, item) in inverters.iter() {
                rested.insert(key.clone(), rest(item));
            }
            Value::Dict(rested)
        }
        _ => Value::List(items.iter().map(|item| rest(item)).collect()),
    };
    let mut result = DeepDict::new(with(devices, "inverters", rested));
    if former.iter().any(|limit| matches!(limit, Value::Bool(_))) {
        return Err(FormerError::value(format!(
            "'{FORMER_IMPORT_LIMIT}' must be a number."
        )));
    }
    let mut limits = Vec::new();
    for limit in former {
        if !matches!(limit, Value::None) {
            // The message of `float()` holds the value, but not the name.
            limits.push(py_float(limit).map_err(|error| {
                if matches!(error.class.as_str(), "TypeError" | "ValueError") {
                    FormerError::value(format!("'{FORMER_IMPORT_LIMIT}' must be a number."))
                } else {
                    error
                }
            })?);
        }
    }
    if limits
        .iter()
        .any(|limit| !(0.0 < *limit && *limit < f64::INFINITY))
    {
        return Err(FormerError::value(format!(
            "'{FORMER_IMPORT_LIMIT}' must be above 0."
        )));
    }
    let given = get(devices, "grid_connection");
    let grid = DeepDict::new(if !truthy(given) {
        Dict::new()
    } else if matches!(given, Value::Model(_)) {
        dump_set(given)?
    } else {
        py_dict(given)?
    });
    let import_limit = get(&grid, "import_limit_w");
    if !matches!(import_limit, Value::None) {
        limits.push(py_float(import_limit)?);
    }
    if let Some(minimum) = py_min(&limits) {
        let grid = with(&grid, "import_limit_w", Value::Float(minimum));
        set_item(
            &mut result,
            Value::from("grid_connection"),
            Value::Dict(grid),
        );
    }
    Ok(Some(result.into_inner()))
}

/// `FORMER_FIELDS.keys() & devices.keys()` in the order Python iterates it with
/// `PYTHONHASHSEED=0`. `_PyDictView_Intersect` walks the smaller view (the right one when
/// both are as long), adds the keys the other holds to a new set one by one, and the set is
/// iterated in the order of its table (`pyset::StrSet`).
fn former_groups(devices: &Dict) -> Vec<&'static str> {
    let walked: Vec<&'static str> = if devices.len() > FORMER_GROUPS.len() {
        FORMER_GROUPS
            .into_iter()
            .filter(|group| devices.get_str(group).is_some())
            .collect()
    } else {
        devices
            .iter()
            .filter_map(|(key, _)| {
                let key = key.as_str_like()?;
                FORMER_GROUPS.into_iter().find(|group| *group == key)
            })
            .collect()
    };
    let set = crate::pyset::StrSet::from_items(walked);
    set.iter()
        .filter_map(|key| FORMER_GROUPS.into_iter().find(|group| *group == key))
        .collect()
}

/// `convert_former_source`: the settings of a settings source, e.g. the environment, with
/// the device fields converted. The import limit is moved later, as the lowest limit of all
/// sources applies.
///
/// # Errors
///
/// See [`convert_former_device`]; the exception of `json.loads` (`crate::pyjson::loads`)
/// for a curve text: `JSONDecodeError`, `ValueError` of an int of more than 4300 digits,
/// `RecursionError`.
pub fn convert_former_source(settings: &Dict) -> Result<Dict, FormerError> {
    let Value::Dict(given) = get(settings, "devices") else {
        return Ok(settings.clone());
    };
    let mut devices = DeepDict::new(given.clone());
    for group in former_groups(given) {
        let Some(Value::Dict(items)) = given.get_str(group) else {
            continue;
        };
        let mut converted = DeepDict::new(items.clone());
        for (key, item) in items.iter() {
            let Value::Dict(item) = item else {
                continue;
            };
            if !has_former_fields_in(group, item) {
                continue;
            }
            let device = match get(item, "dc_to_ac_efficiency_curve") {
                // The environment does not decode unknown fields.
                Value::Str(curve) => {
                    let curve = crate::pyjson::loads(curve)
                        .map_err(|error| FormerError::new(error.class, error.message))?;
                    let decoded = DeepDict::new(with(item, "dc_to_ac_efficiency_curve", curve));
                    convert_former_device(group, &decoded, false, false)?
                }
                _ => convert_former_device(group, item, false, false)?,
            };
            set_item(&mut converted, key.clone(), Value::Dict(device));
        }
        set_item(
            &mut devices,
            Value::from(group),
            Value::Dict(converted.into_inner()),
        );
    }
    Ok(with(settings, "devices", Value::Dict(devices.into_inner())))
}

/// `_has_own_limits`: whether a device has settings its former fields can not express.
#[must_use]
pub fn has_own_limits(device: &ModelInstance) -> bool {
    let none = Value::None;
    let field = |model: &ModelInstance, name: &str| model.get(name).cloned().unwrap_or(Value::None);
    let adjustment: &ModelInstance = match device.get("profile_adjustment") {
        Some(Value::Model(adjustment)) => adjustment,
        _ => return false,
    };
    if let Some(profile) = device.get("inverter_profile") {
        let known = py_eq(profile, &Value::from(LEGACY_INVERTER_PROFILE))
            || py_eq(profile, &Value::from("generic-hybrid"));
        return !known || !py_eq(&field(adjustment, "max_power_w"), &none);
    }
    let profile = field(device, "battery_profile");
    let known = py_eq(&profile, &Value::from(LEGACY_BATTERY_PROFILE))
        || py_eq(&profile, &Value::from("generic-lfp"));
    !known
        || !py_eq(
            &field(adjustment, "max_charge_power_w"),
            &field(adjustment, "max_discharge_power_w"),
        )
        || py_eq(
            &field(device, "grid_export_rates"),
            &Value::List(Vec::new()),
        )
}

/// `(value or {}).get("import_limit_w")`.
fn import_limit_of(grid: &Value) -> Result<Value, FormerError> {
    if !truthy(grid) {
        return Ok(Value::None);
    }
    match grid {
        Value::Dict(grid) => Ok(get(grid, "import_limit_w").clone()),
        other => Err(FormerError::no_get(other)),
    }
}

/// The result of [`convert_client_devices`].
#[derive(Debug, Clone)]
pub struct ClientDevices {
    /// The converted devices, or the given ones.
    pub devices: Dict,
    /// Whether a value was converted or moved. Python returns the given object otherwise.
    pub changed: bool,
}

/// `convert_client_devices`: the devices a client sends with the former fields converted.
///
/// `replace` states that the devices replace the current ones (otherwise they are merged);
/// `former_version` that the client names a version before device profiles, so new devices
/// have the former defaults, as in a file.
///
/// # Errors
///
/// `ValueError` if a value can not be converted, or a limit would be lost or raised that the
/// former fields can not express.
pub fn convert_client_devices(
    devices: &Dict,
    current: &dyn CurrentDevices,
    replace: bool,
    former_version: bool,
    direct_marketing: bool,
) -> Result<ClientDevices, FormerError> {
    let mut result = DeepDict::new(devices.clone());
    let mut changed = false;
    for group in former_groups(devices) {
        let Some(Value::Dict(items)) = devices.get_str(group) else {
            continue;
        };
        let mut converted = DeepDict::new(items.clone());
        for (key, item) in items.iter() {
            let device = match key {
                Value::Str(key) => current.device(group, key),
                _ => None,
            };
            let Value::Dict(item) = item else {
                // Neither a former device nor one with the former import limit.
                continue;
            };
            let has_profile_keys = PROFILE_KEYS.iter().any(|name| holds(item, name));
            let former = has_former_fields_in(group, item)
                || (former_version && device.is_none() && !has_profile_keys);
            // The former import limit is moved below, but its client does not know own limits.
            if !former && !(group == "inverters" && holds(item, FORMER_IMPORT_LIMIT)) {
                continue;
            }
            let complete = (replace || device.is_none()) && !has_profile_keys;
            if let Some(device) = device
                && (complete || holds(item, "max_charge_power_w") && group != "inverters")
                && has_own_limits(device)
            {
                return Err(FormerError::value(format!(
                    "devices/{group}/{} has settings that need the new fields.",
                    key.str()
                )));
            }
            if former {
                let device = convert_former_device(group, item, complete, direct_marketing)?;
                set_item(&mut converted, key.clone(), Value::Dict(device));
                changed = true;
            }
        }
        set_item(
            &mut result,
            Value::from(group),
            Value::Dict(converted.into_inner()),
        );
    }
    let mut moved = match move_former_import_limit(&result)? {
        None => result,
        Some(moved) => {
            drop(result);
            let mut moved = DeepDict::new(moved);
            changed = true;
            let limit = import_limit_of(get(&moved, "grid_connection"))?;
            let current_grid = current.grid_connection();
            let current_limit = match current_grid {
                Value::Model(grid) => grid.get("import_limit_w").cloned().unwrap_or(Value::None),
                _ => Value::None,
            };
            if !matches!(current_limit, Value::None) {
                let raises = match &limit {
                    Value::None => true,
                    limit => try_py_compare(limit, &current_limit, CompareOp::Gt)?,
                };
                if raises {
                    return Err(FormerError::value(format!(
                        "'{FORMER_IMPORT_LIMIT}' can not raise the limit; set \
                         devices/grid_connection/import_limit_w."
                    )));
                }
            }
            if replace
                && !matches!(limit, Value::None)
                && matches!(get(devices, "grid_connection"), Value::None)
            {
                // Only the import limit changes. The other settings, e.g. the export limit,
                // are kept.
                let grid = with(&dump_set(current_grid)?, "import_limit_w", limit);
                set_item(
                    &mut moved,
                    Value::from("grid_connection"),
                    Value::Dict(grid),
                );
            }
            moved
        }
    };
    if replace && changed && !holds(&moved, "grid_connection") {
        moved.insert(
            Value::from("grid_connection"),
            current.grid_connection().clone(),
        );
    }
    Ok(if changed {
        ClientDevices {
            devices: moved.into_inner(),
            changed,
        }
    } else {
        drop(moved);
        ClientDevices {
            devices: devices.clone(),
            changed,
        }
    })
}

/// Takes the value at the path of string keys out of a dict, or `None`; `None` stays in
/// its place, and the caller drops the rest of the dict.
fn take_path(dict: &mut Dict, keys: &[&str]) -> Value {
    let Some((last, path)) = keys.split_last() else {
        return Value::None;
    };
    let mut current = dict;
    for key in path {
        match current.get_mut(&Value::from(*key)) {
            Some(Value::Dict(items)) => current = items,
            _ => return Value::None,
        }
    }
    current
        .get_mut(&Value::from(*last))
        .map_or(Value::None, |slot| std::mem::replace(slot, Value::None))
}

/// `convert_client_value`: what to set instead of a value a client sets by its
/// configuration path: `(path, value, import limit)`. The import limit of the grid
/// connection, if not `None`, has to be set as well; it is the value the conversion
/// computed (a float).
///
/// # Errors
///
/// See [`convert_client_devices`].
pub fn convert_client_value(
    path: &str,
    value: &Value,
    current: &dyn CurrentDevices,
    direct_marketing: bool,
) -> Result<(String, Value, Value), FormerError> {
    let unchanged = || Ok((path.to_owned(), value.clone(), Value::None));
    let keys: Vec<&str> = path.trim_matches('/').split('/').collect();
    if keys.first() != Some(&"devices") {
        return unchanged();
    }
    let group = keys.get(1).copied().unwrap_or("");
    if group.is_empty()
        && let Value::Dict(value) = value
    {
        let devices = convert_client_devices(value, current, true, false, direct_marketing)?;
        return Ok((path.to_owned(), Value::Dict(devices.devices), Value::None));
    }
    if keys.len() == 2 && former_fields(group).is_some() {
        let mut devices = DeepDict::new(Dict::new());
        devices.insert(Value::from(group), value.clone());
        let converted = convert_client_devices(&devices, current, true, false, direct_marketing)?;
        let changed = converted.changed;
        let mut converted = DeepDict::new(converted.devices);
        // `devices[group] is value`: the collection is copied whenever a value changes.
        if !changed {
            return unchanged();
        }
        let limit = match get(&converted, "grid_connection") {
            Value::Dict(grid) => get(grid, "import_limit_w").clone(),
            _ => Value::None,
        };
        let items = converted.remove(&Value::from(group)).unwrap_or(Value::None);
        return Ok((path.to_owned(), items, limit));
    }
    let (Some(fields), [_, _, device_id, field]) = (former_fields(group), keys.as_slice()) else {
        return unchanged();
    };
    let single = {
        let mut item = Dict::new();
        item.insert(Value::from(*field), value.clone());
        let mut items = Dict::new();
        items.insert(Value::from(*device_id), Value::Dict(item));
        let mut devices = DeepDict::new(Dict::new());
        devices.insert(Value::from(group), Value::Dict(items));
        devices
    };
    if group == "inverters" && *field == FORMER_IMPORT_LIMIT {
        let converted =
            DeepDict::new(convert_client_devices(&single, current, false, false, false)?.devices);
        let limit = import_limit_of(get(&converted, "grid_connection"))?;
        return Ok((
            "devices/grid_connection/import_limit_w".to_owned(),
            limit,
            Value::None,
        ));
    }
    if !fields.iter().any(|(name, _, _)| name == field) {
        return unchanged();
    }
    let mut converted =
        DeepDict::new(convert_client_devices(&single, current, false, false, false)?.devices);
    drop(single);
    let adjustment = DeepValue(take_path(
        &mut converted,
        &[group, device_id, "profile_adjustment"],
    ));
    drop(converted);
    let Value::Dict(adjustment) = &adjustment.0 else {
        // The former field is always converted, into a dict.
        return Err(FormerError::new(
            "TypeError",
            "the profile adjustment is no dict",
        ));
    };
    if let Some(device) = current.device(group, device_id) {
        let present = device
            .get("profile_adjustment")
            .ok_or_else(|| FormerError::new("AttributeError", "no profile_adjustment"))?;
        let mut merged = DeepDict::new(dump_set(present)?);
        for (key, item) in adjustment.iter() {
            set_item(&mut merged, key.clone(), item.clone());
        }
        return Ok((
            format!("devices/{group}/{device_id}/profile_adjustment"),
            Value::Dict(merged.into_inner()),
            Value::None,
        ));
    }
    Ok((
        format!("devices/{group}/{device_id}/profile_adjustment"),
        Value::Dict(adjustment.clone()),
        Value::None,
    ))
}
