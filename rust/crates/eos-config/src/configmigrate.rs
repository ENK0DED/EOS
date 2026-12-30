//! `config/configmigrate.py`: the migration of the configuration of an older version, as
//! data ([`migrate_config_data`], [`migrate_file_data`]) and as file
//! ([`migrate_config_file`]).
//!
//! The data is JSON of a file or of a client: it is walked with stacks of its own, never
//! by recursion. The counts of the migration (`mapped_count`, `auto_count`,
//! `skipped_paths`) are module globals in Python that only the log reads; here they are in
//! the result of [`migrate_config_data`].
//!
//! Python iterates the device collections of a file from before device profiles in the
//! order of a set (`FORMER_FIELDS.keys() & devices.keys()`), which only decides which error
//! comes first when several collections hold one; the port iterates them as Python does
//! with `PYTHONHASHSEED=0` (see `eos_devsettings::formersettings`).

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eos_coremodel::pydantic::{PrivateStore, set_nested_value_detailed};
use eos_devsettings::formersettings::{
    FORMER_GROUPS, PROFILE_KEYS, convert_former_device, has_former_fields, is_former_version,
    move_former_import_limit, uses_direct_marketing,
};
use eos_pydantic::model;
use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::value::{CompareOp, Dict, Value, py_eq, try_py_compare};

use crate::base::new_instance;
use crate::classes::Classes;
use crate::devices::DEVICE_COLLECTIONS;
use crate::error::{
    Error, from_fn, from_former, from_settings, os_error, os_error2, raised, text_without_values,
    value_error,
};
use crate::general::{GeneralOf, ZONE_FIELDS};

/// `class MigrationError(ValueError)`: the content of a configuration file can be read, but
/// not be migrated.
pub const MIGRATION_ERROR: &str = "MigrationError";

/// `_DEVICE_KEY_PREFIXES`: the device collections that were lists, with the prefix of the
/// key of a device without `device_id`.
pub const DEVICE_KEY_PREFIXES: [(&str, &str); 4] = [
    ("batteries", "bat"),
    ("electric_vehicles", "ev"),
    ("inverters", "inv"),
    ("home_appliances", "appliance"),
];

fn prefix_of(group: &str) -> Option<&'static str> {
    DEVICE_KEY_PREFIXES
        .iter()
        .find(|(name, _)| *name == group)
        .map(|(_, prefix)| *prefix)
}

/// `_BATTERY_FIELDS_NOW_COMPUTED`.
const BATTERY_FIELDS_NOW_COMPUTED: [&str; 2] = ["charging_efficiency", "discharging_efficiency"];

/// `_BATTERY_FIELDS_TO_ADJUSTMENT`: (legacy name, field of the profile adjustment).
const BATTERY_FIELDS_TO_ADJUSTMENT: [(&str, &str); 7] = [
    ("capacity_wh", "nominal_capacity_wh"),
    ("max_charge_power_w", "max_charge_power_w"),
    ("nominal_capacity_wh", "nominal_capacity_wh"),
    ("max_charge_power_limit_w", "max_charge_power_w"),
    ("max_discharge_power_limit_w", "max_discharge_power_w"),
    ("full_charge_interval_days", "full_charge_interval_days"),
    (
        "full_charge_detect_percentage",
        "full_charge_detect_percentage",
    ),
];

/// `_BATTERY_FIELDS_NOW_IN_PROFILE`.
const BATTERY_FIELDS_NOW_IN_PROFILE: [&str; 1] = ["cell_chemistry"];

/// `_BATTERY_PROFILE_KEYS`.
const BATTERY_PROFILE_KEYS: [&str; 5] = [
    "battery_profile",
    "profile_adjustment",
    "nominal_capacity_wh",
    "max_charge_power_limit_w",
    "max_discharge_power_limit_w",
];

/// `_INVERTER_FIELDS_TO_ADJUSTMENT`.
const INVERTER_FIELDS_TO_ADJUSTMENT: [(&str, &str); 2] = [
    ("max_power_w", "nominal_power_w"),
    ("max_ac_charge_power_w", "max_ac_charge_power_w"),
];

/// `_INVERTER_FIELDS_NOW_IN_PROFILE`.
const INVERTER_FIELDS_NOW_IN_PROFILE: [&str; 4] = [
    "ac_to_dc_efficiency",
    "dc_to_ac_efficiency",
    "dc_to_ac_efficiency_curve",
    "ac_charge_limits_total_charge",
];

/// The former field and the field of the profile adjustment of `FORMER_FIELDS["batteries"]`
/// (`formersettings.py`), which `eos-devsettings` keeps private.
const FORMER_BATTERY_ADJUSTMENT: [(&str, &str); 4] = [
    ("capacity_wh", "nominal_capacity_wh"),
    ("max_charge_power_w", "max_charge_power_w"),
    ("charging_efficiency", "charge_efficiency"),
    ("discharging_efficiency", "discharge_efficiency"),
];

/// The same of `FORMER_FIELDS["inverters"]`.
const FORMER_INVERTER_ADJUSTMENT: [(&str, &str); 6] = [
    ("max_power_w", "nominal_power_w"),
    ("max_ac_charge_power_w", "max_ac_charge_power_w"),
    ("ac_to_dc_efficiency", "ac_to_dc_efficiency"),
    ("dc_to_ac_efficiency", "dc_to_ac_efficiency"),
    ("dc_to_ac_efficiency_curve", "dc_to_ac_efficiency_curve"),
    (
        "ac_charge_limits_total_charge",
        "ac_charge_limits_total_charge",
    ),
];

fn key(name: &str) -> Value {
    Value::Str(name.to_owned())
}

/// `bool(value)`.
#[must_use]
pub fn truthy(value: &Value) -> bool {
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

/// `dict.pop(name, None)`.
fn pop(dict: &mut Dict, name: &str) -> Option<Value> {
    dict.remove(&key(name))
}

/// `dict.setdefault(name, value)`.
fn setdefault(dict: &mut Dict, name: &str, value: Value) {
    if dict.get_str(name).is_none() {
        dict.insert(key(name), value);
    }
}

/// `str.isdecimal()`.
fn isdecimal(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| eos_time::pystr::decimal_value(c).is_some())
}

/// `int(text)` of a decimal text, `None` beyond `u64`.
fn decimal_index(text: &str) -> Option<u64> {
    let mut index: u64 = 0;
    for c in text.chars() {
        let digit = u64::from(eos_time::pystr::decimal_value(c)?);
        index = index.checked_mul(10)?.checked_add(digit)?;
    }
    Some(index)
}

/// `_device_key(item, prefix, index)`: `item.get("device_id") or f"{prefix}{index}"`.
fn device_key(item: &Dict, prefix: &str, index: u64) -> Value {
    match item.get_str("device_id") {
        Some(id) if truthy(id) => id.clone(),
        _ => Value::Str(format!("{prefix}{index}")),
    }
}

/// The item migration of a device collection.
#[derive(Debug, Clone, Copy)]
enum ItemMigration {
    None,
    Battery,
    Inverter,
}

/// `_list_to_device_dict(prefix, migrate_item)(value)`.
fn list_to_device_dict(
    prefix: &str,
    migrate: ItemMigration,
    value: &Value,
) -> Result<Value, Error> {
    let entries: Vec<(Value, &Value)> = match value {
        Value::List(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (Value::from(i64::try_from(index).unwrap_or(i64::MAX)), item))
            .collect(),
        Value::Dict(items) => items.iter().map(|(k, v)| (k.clone(), v)).collect(),
        other => return Ok(other.clone()),
    };
    let is_list = matches!(value, Value::List(_));
    let mut result = Dict::new();
    for (index, original) in entries {
        let Value::Dict(original) = original else {
            return Err(value_error("Device settings must be an object"));
        };
        let mut item = original.clone();
        let device_id = if is_list {
            let position = match &index {
                Value::Int(int) => int
                    .as_i64()
                    .and_then(|i| u64::try_from(i).ok())
                    .unwrap_or(0),
                _ => 0,
            };
            device_key(&item, prefix, position)
        } else {
            index
        };
        let Value::Str(id) = &device_id else {
            return Err(value_error("Device identifiers must be strings"));
        };
        if result.get(&device_id).is_some() {
            return Err(value_error(format!(
                "Duplicate device_id: {}",
                Value::Str(id.clone()).repr()
            )));
        }
        setdefault(&mut item, "device_id", device_id.clone());
        if let Some(cost) = pop(&mut item, "levelized_cost_of_storage_kwh") {
            setdefault(&mut item, "levelized_cost_of_storage_amt_kwh", cost);
        }
        match migrate {
            ItemMigration::None => {}
            ItemMigration::Battery => migrate_battery_item(&mut item),
            ItemMigration::Inverter => migrate_inverter_item(&mut item),
        }
        result.insert(device_id, Value::Dict(item));
    }
    Ok(Value::Dict(result))
}

/// The profile adjustment of an item: a copy of its dict, `{}` otherwise.
fn adjustment_of(item: &Dict) -> Dict {
    match item.get_str("profile_adjustment") {
        Some(Value::Dict(adjustment)) => adjustment.clone(),
        _ => Dict::new(),
    }
}

/// `_migrate_battery_item(item)`.
fn migrate_battery_item(item: &mut Dict) {
    let mut adjustment = adjustment_of(item);
    for (legacy, new) in BATTERY_FIELDS_TO_ADJUSTMENT {
        if let Some(value) = pop(item, legacy)
            && !matches!(value, Value::None)
        {
            setdefault(&mut adjustment, new, value);
        }
    }
    for name in BATTERY_FIELDS_NOW_COMPUTED {
        if let Some(value) = pop(item, name)
            && !matches!(value, Value::None)
        {
            eos_log::error!(
                "config.configmigrate",
                "Battery '{}': '{name}' {} is no longer a setting; the efficiency of the \
                     battery profile applies. Adapt the battery profile if needed.",
                item.get_str("device_id")
                    .map_or_else(|| "None".to_owned(), Value::str),
                value.str()
            );
        }
    }
    for name in BATTERY_FIELDS_NOW_IN_PROFILE {
        pop(item, name);
    }
    if !adjustment.is_empty() {
        item.insert(key("profile_adjustment"), Value::Dict(adjustment));
    }
}

/// `_migrate_inverter_item(item)`.
fn migrate_inverter_item(item: &mut Dict) {
    let mut adjustment = adjustment_of(item);
    for (legacy, new) in INVERTER_FIELDS_TO_ADJUSTMENT {
        if let Some(value) = pop(item, legacy)
            && !matches!(value, Value::None)
        {
            setdefault(&mut adjustment, new, value);
        }
    }
    if item
        .get_str("ac_to_dc_efficiency")
        .is_some_and(|v| py_eq(v, &Value::from(0)))
    {
        adjustment.insert(key("max_ac_charge_power_w"), Value::from(0));
    }
    let dropped: Vec<&str> = INVERTER_FIELDS_NOW_IN_PROFILE
        .into_iter()
        .filter(|name| item.get_str(name).is_some())
        .collect();
    let device_id = item
        .get_str("device_id")
        .map_or_else(|| "None".to_owned(), Value::str);
    if matches!(
        item.get_str("ac_charge_limits_total_charge"),
        Some(Value::Bool(true))
    ) {
        eos_log::warning!(
            "config.configmigrate",
            "Inverter '{device_id}': 'ac_charge_limits_total_charge' is a property of the \
                 inverter profile now. The default profile does not limit PV charging by the \
                 AC charge power; select an inverter profile that does."
        );
    }
    for name in &dropped {
        pop(item, name);
    }
    if !dropped.is_empty() {
        eos_log::error!(
            "config.configmigrate",
            "Inverter '{device_id}': dropped {}; the values of inverter profile '{}' \
                 apply. Adapt the inverter profile if needed.",
            dropped.join(", "),
            item.get_str("inverter_profile")
                .map_or_else(|| "generic-hybrid".to_owned(), Value::str)
        );
    }
    if !adjustment.is_empty() {
        item.insert(key("profile_adjustment"), Value::Dict(adjustment));
    }
}

/// The parts of `path.strip("/").split("/")` of a key that is a `str`, none otherwise.
fn parts_of(path: &Value) -> Vec<String> {
    match path {
        Value::Str(text) => text
            .trim_matches('/')
            .split('/')
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// `_migrate_config_entity_ids(value)`.
fn migrate_config_entity_ids(value: &Value) -> Value {
    let Value::Dict(entries) = value else {
        return value.clone();
    };
    // `dict(_BATTERY_FIELDS_TO_ADJUSTMENT)` updated by the former battery fields.
    let mut moved: Vec<(&str, &str)> = Vec::new();
    for (name, field) in BATTERY_FIELDS_TO_ADJUSTMENT
        .into_iter()
        .chain(FORMER_BATTERY_ADJUSTMENT)
    {
        match moved.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 = field,
            None => moved.push((name, field)),
        }
    }
    let lookup = |table: &[(&str, &'static str)], name: &str| -> Option<&'static str> {
        table.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    };
    let mut result = Dict::new();
    for (path, entity_id) in entries.iter() {
        let parts = parts_of(path);
        let mut path = path.clone();
        if parts.len() == 4
            && parts[0] == "devices"
            && parts[1] == "inverters"
            && let Some(field) = lookup(&FORMER_INVERTER_ADJUSTMENT, &parts[3])
        {
            path = Value::Str(format!(
                "{}/{}/{}/profile_adjustment/{field}",
                parts[0], parts[1], parts[2]
            ));
        }
        if parts.len() == 4
            && parts[0] == "devices"
            && (parts[1] == "batteries" || parts[1] == "electric_vehicles")
        {
            let field = moved.iter().find(|(n, _)| *n == parts[3]).map(|(_, f)| *f);
            if let Some(field) = field {
                path = Value::Str(format!(
                    "{}/{}/{}/profile_adjustment/{field}",
                    parts[0], parts[1], parts[2]
                ));
            } else if BATTERY_FIELDS_NOW_IN_PROFILE.contains(&parts[3].as_str()) {
                eos_log::warning!(
                    "config.configmigrate",
                    "Dropping Home Assistant config entity '{}' for '{}': the value comes \
                         from the battery profile now.",
                    entity_id.str(),
                    path.str()
                );
                continue;
            }
        }
        if let Value::Str(text) = &path {
            let canonical = eos_commonsettings::optimization::planning_setting_path(text);
            if canonical != *text && entries.get_str(&canonical).is_some() {
                continue;
            }
            path = Value::Str(canonical);
        }
        result.insert(path, entity_id.clone());
    }
    for (path, entity_id) in entries.iter() {
        let parts = parts_of(path);
        if parts.len() == 4
            && parts[0] == "devices"
            && (parts[1] == "batteries" || parts[1] == "electric_vehicles")
            && parts[3] == "max_charge_power_w"
        {
            let discharge = format!(
                "{}/{}/{}/profile_adjustment/max_discharge_power_w",
                parts[0], parts[1], parts[2]
            );
            if result.get_str(&discharge).is_none() {
                result.insert(Value::Str(discharge), entity_id.clone());
            }
        }
    }
    Value::Dict(result)
}

/// `_migrate_config_entity_device_positions(config_data)`.
fn migrate_config_entity_device_positions(config_data: Dict) -> Dict {
    let entity_ids = match config_data.get_str("adapter") {
        Some(Value::Dict(adapter)) => match adapter.get_str("homeassistant") {
            Some(Value::Dict(homeassistant)) => match homeassistant.get_str("config_entity_ids") {
                Some(Value::Dict(entity_ids)) => entity_ids.clone(),
                _ => return config_data,
            },
            _ => return config_data,
        },
        _ => return config_data,
    };
    let empty = Dict::new();
    let devices = match config_data.get_str("devices") {
        Some(Value::Dict(devices)) => devices,
        _ => &empty,
    };
    let mut result = Dict::new();
    let mut by_position = Dict::new();
    for (path, entity_id) in entity_ids.iter() {
        let parts = parts_of(path);
        let addressed = parts.len() >= 3
            && parts[0] == "devices"
            && prefix_of(&parts[1]).is_some()
            && isdecimal(&parts[2])
            && !matches!(devices.get_str(&parts[1]), Some(Value::Dict(_)));
        if !addressed {
            result.insert(path.clone(), entity_id.clone());
            continue;
        }
        let prefix = prefix_of(&parts[1]).unwrap_or_default();
        let index = decimal_index(&parts[2]);
        let item = match (devices.get_str(&parts[1]), index) {
            (Some(Value::List(items)), Some(index)) => {
                usize::try_from(index).ok().and_then(|i| items.get(i))
            }
            _ => None,
        };
        let device_id = match (item, index) {
            (Some(Value::Dict(item)), Some(index)) => Some(device_key(item, prefix, index)),
            _ => None,
        };
        let Some(Value::Str(device_id)) = device_id else {
            eos_log::warning!(
                "config.configmigrate",
                "Home Assistant config entity '{}' for '{}': there is no device at list \
                     position {}. Address the device by its device_id.",
                entity_id.str(),
                path.str(),
                parts[2]
            );
            result.insert(path.clone(), entity_id.clone());
            continue;
        };
        let mut new_parts = vec!["devices".to_owned(), parts[1].clone(), device_id];
        new_parts.extend(parts[3..].iter().cloned());
        by_position.insert(Value::Str(new_parts.join("/")), entity_id.clone());
    }
    for (path, entity_id) in by_position.into_pairs() {
        if let Some(replaced) = result.get(&path)
            && !py_eq(replaced, &entity_id)
        {
            eos_log::warning!(
                "config.configmigrate",
                "Home Assistant config entity '{}' for '{}' is replaced by '{}', which \
                     addressed the device by its list position.",
                replaced.str(),
                path.str(),
                entity_id.str()
            );
        }
        result.insert(path, entity_id);
    }
    let mut config_data = config_data;
    if let Some(Value::Dict(adapter)) = config_data.get_mut(&key("adapter"))
        && let Some(Value::Dict(homeassistant)) = adapter.get_mut(&key("homeassistant"))
    {
        homeassistant.insert(key("config_entity_ids"), Value::Dict(result));
    }
    config_data
}

/// `FORMER_FIELDS.keys() & devices.keys()` in the order Python iterates it with
/// `PYTHONHASHSEED=0`: `_PyDictView_Intersect` walks the smaller view (the right one when
/// both are as long) and adds the keys the other holds to a new set.
fn former_groups(devices: &Dict) -> Vec<&'static str> {
    let walked: Vec<&'static str> = if devices.len() > FORMER_GROUPS.len() {
        FORMER_GROUPS
            .into_iter()
            .filter(|group| devices.get_str(group).is_some())
            .collect()
    } else {
        devices
            .iter()
            .filter_map(|(k, _)| {
                let k = k.as_str_like()?;
                FORMER_GROUPS.into_iter().find(|group| *group == k)
            })
            .collect()
    };
    let set = eos_devsettings::pyset::StrSet::from_items(walked);
    set.iter()
        .filter_map(|k| FORMER_GROUPS.into_iter().find(|group| *group == k))
        .collect()
}

/// `_convert_devices_before_profiles(config_data)`.
fn convert_devices_before_profiles(config_data: Dict) -> Result<Dict, Error> {
    let Some(Value::Dict(devices)) = config_data.get_str("devices") else {
        return Ok(config_data);
    };
    let whole = Value::Dict(config_data.clone());
    let former_version = is_former_version(&whole);
    let direct_marketing = uses_direct_marketing(&whole, None);
    let has_version = matches!(
        config_data.get_str("general"),
        Some(Value::Dict(general)) if general.get_str("version").is_some_and(truthy)
    );
    let convert = |group: &str, item: &Value| -> Result<Value, Error> {
        let Value::Dict(fields) = item else {
            return Ok(item.clone());
        };
        if PROFILE_KEYS.iter().any(|k| fields.get_str(k).is_some()) {
            return Ok(item.clone());
        }
        if former_version || has_former_fields(group, item) {
            return convert_former_device(group, fields, true, direct_marketing)
                .map(Value::Dict)
                .map_err(from_former);
        }
        if !has_version
            && (group == "batteries" || group == "electric_vehicles")
            && !BATTERY_PROFILE_KEYS
                .iter()
                .any(|k| fields.get_str(k).is_some())
        {
            let mut converted = fields.clone();
            converted.insert(
                key("profile_adjustment"),
                Value::Dict(Dict::from_str_pairs(vec![
                    ("nominal_capacity_wh".into(), Value::from(8000)),
                    ("max_charge_power_w".into(), Value::Float(5000.0)),
                    ("max_discharge_power_w".into(), Value::Float(5000.0)),
                ])),
            );
            return Ok(Value::Dict(converted));
        }
        Ok(item.clone())
    };
    let mut devices = devices.clone();
    for group in former_groups(&devices) {
        let converted = match devices.get_str(group) {
            Some(Value::Dict(items)) => {
                let mut out = Dict::new();
                for (k, item) in items.iter() {
                    out.insert(k.clone(), convert(group, item)?);
                }
                Value::Dict(out)
            }
            Some(Value::List(items)) => Value::List(
                items
                    .iter()
                    .map(|item| convert(group, item))
                    .collect::<Result<_, _>>()?,
            ),
            _ => continue,
        };
        devices.insert(key(group), converted);
    }
    let devices = match move_former_import_limit(&devices).map_err(from_former)? {
        Some(moved) => moved,
        None => devices,
    };
    let mut config_data = config_data;
    config_data.insert(key("devices"), Value::Dict(devices));
    Ok(config_data)
}

/// A map entry that moved: section, map name, old key and new key.
struct Renamed {
    section: &'static str,
    map: &'static str,
    old: Value,
    new: Value,
}

/// `_key_maps_by_id(config_data)`: the device maps and the thermal zones keyed by the id of
/// their entries. An entry whose key differs from its `device_id` (`zone_id`) moves to the
/// key of its id: the id is what other settings refer to. Home Assistant config paths that
/// name the old key follow the entry. Entries without an id keep their key.
///
/// # Errors
///
/// `ValueError` where two entries of a map would get the same key.
fn key_maps_by_id(mut config_data: Dict) -> Result<Dict, Error> {
    let maps = DEVICE_COLLECTIONS
        .into_iter()
        .map(|group| ("devices", group, "device_id"))
        .chain([("thermal", "zones", "zone_id")]);
    let mut renamed: Vec<Renamed> = Vec::new();
    for (section, map, id_field) in maps {
        let Some(Value::Dict(container)) = config_data.get_mut(&key(section)) else {
            continue;
        };
        let Some(Value::Dict(entries)) = container.get_str(map) else {
            continue;
        };
        let mut keyed = Dict::new();
        let mut old_key_of = Dict::new();
        let before = renamed.len();
        for (old, entry) in entries.iter() {
            let new = match entry {
                Value::Dict(fields) => match fields.get_str(id_field) {
                    Some(Value::Str(id)) if !id.is_empty() => Value::Str(id.clone()),
                    _ => old.clone(),
                },
                _ => old.clone(),
            };
            if let Some(first) = old_key_of.get(&new) {
                return Err(value_error(format!(
                    "{section}/{map}: the entries {} and {} both have the {id_field} {}. Give \
                     every entry its own {id_field}.",
                    first.repr(),
                    old.repr(),
                    new.repr()
                )));
            }
            keyed.insert(new.clone(), entry.clone());
            old_key_of.insert(new.clone(), old.clone());
            if !py_eq(&new, old) {
                eos_log::warning!(
                    "config.configmigrate",
                    "{section}/{map}: the entry {} has the {id_field} {new}. It is stored \
                         under {new}, as other settings refer to the {id_field}.",
                    old.repr(),
                    new = new.repr()
                );
                renamed.push(Renamed {
                    section,
                    map,
                    old: old.clone(),
                    new,
                });
            }
        }
        if renamed.len() > before {
            container.insert(key(map), Value::Dict(keyed));
        }
    }
    if !renamed.is_empty() {
        follow_renamed_keys(&mut config_data, &renamed);
    }
    Ok(config_data)
}

/// `_follow_renamed_keys(config_data, renamed)`: the old keys of moved entries renamed in
/// the config paths of the Home Assistant adapter. A path with the old key addressed the
/// entry, so it wins over a path that has the new key already. Measurement keys are not
/// renamed, as a key that starts with the old key may belong to another device: a warning
/// names them.
fn follow_renamed_keys(config_data: &mut Dict, renamed: &[Renamed]) {
    let Some(Value::Dict(adapter)) = config_data.get_mut(&key("adapter")) else {
        return;
    };
    let Some(Value::Dict(homeassistant)) = adapter.get_mut(&key("homeassistant")) else {
        return;
    };
    if let Some(Value::Dict(entity_ids)) = homeassistant.get_mut(&key("config_entity_ids")) {
        let mut kept = Dict::new();
        let mut moved = Vec::new();
        for (path, entity_id) in entity_ids.iter() {
            let parts = parts_of(path);
            let new = renamed.iter().find(|entry| {
                parts.len() >= 3
                    && parts[0] == entry.section
                    && parts[1] == entry.map
                    && entry.old.as_str_like() == Some(&parts[2])
            });
            match new {
                None => kept.insert(path.clone(), entity_id.clone()),
                Some(entry) => {
                    let mut path = vec![parts[0].clone(), parts[1].clone(), entry.new.str()];
                    path.extend(parts[3..].iter().cloned());
                    moved.push((Value::Str(path.join("/")), entity_id.clone()));
                }
            }
        }
        for (path, entity_id) in moved {
            kept.insert(path, entity_id);
        }
        *entity_ids = kept;
    }
    if let Some(Value::Dict(ids)) = homeassistant.get_str("device_measurement_entity_ids") {
        for entry in renamed.iter().filter(|entry| entry.section == "devices") {
            let prefix = format!("{}-", entry.old.str());
            let stale: Vec<Value> = ids
                .iter()
                .filter(|(id, _)| id.as_str_like().is_some_and(|id| id.starts_with(&prefix)))
                .map(|(id, _)| id.clone())
                .collect();
            if !stale.is_empty() {
                eos_log::warning!(
                    "config.configmigrate",
                    "adapter/homeassistant/device_measurement_entity_ids: {} start with the \
                         old key {} of a device, its measurement keys start with {}. Change \
                         them by hand.",
                    Value::List(stale).repr(),
                    entry.old.repr(),
                    entry.new.repr()
                );
            }
        }
    }
}

/// A transformation of `MIGRATION_MAP`.
#[derive(Debug, Clone, Copy)]
enum Transform {
    /// `lambda v: v if isinstance(v, list) else None`.
    OnlyList,
    /// `_migrate_config_entity_ids`.
    ConfigEntityIds,
    /// `_list_to_device_dict(prefix, migrate_item)`.
    Devices(&'static str, ItemMigration),
    /// The fixed feed-in tariff as one time window of 24 hours.
    FeedInTariff,
    /// The charge rates in percent as fractions.
    Percent,
}

/// A value of `MIGRATION_MAP`.
#[derive(Debug, Clone, Copy)]
enum Mapping {
    /// `None`: dropped.
    Drop,
    /// A new path.
    Rename(&'static str),
    /// A new path and a transformation.
    Transform(&'static str, Transform),
    /// A new path and `_KEEP_DEFAULT`.
    KeepDefault(&'static str),
}

/// `MIGRATION_MAP` in its order.
const MIGRATION_MAP: [(&str, Mapping); 59] = [
    (
        "adapter/homeassistant/optimization_solution_entity_ids",
        Mapping::Transform(
            "adapter/homeassistant/solution_entity_ids",
            Transform::OnlyList,
        ),
    ),
    (
        "adapter/homeassistant/config_entity_ids",
        Mapping::Transform(
            "adapter/homeassistant/config_entity_ids",
            Transform::ConfigEntityIds,
        ),
    ),
    (
        "devices/batteries",
        Mapping::Transform(
            "devices/batteries",
            Transform::Devices("bat", ItemMigration::Battery),
        ),
    ),
    ("devices/batteries/0/initial_soc_percentage", Mapping::Drop),
    (
        "devices/electric_vehicles",
        Mapping::Transform(
            "devices/electric_vehicles",
            Transform::Devices("ev", ItemMigration::Battery),
        ),
    ),
    (
        "devices/electric_vehicles/0/initial_soc_percentage",
        Mapping::Drop,
    ),
    (
        "devices/inverters",
        Mapping::Transform(
            "devices/inverters",
            Transform::Devices("inv", ItemMigration::Inverter),
        ),
    ),
    (
        "devices/home_appliances",
        Mapping::Transform(
            "devices/home_appliances",
            Transform::Devices("appliance", ItemMigration::None),
        ),
    ),
    ("elecprice/charges_kwh", Mapping::Drop),
    ("elecprice/vat_rate", Mapping::Drop),
    (
        "elecprice/elecpricefixed/time_windows",
        Mapping::Rename("elecprice/elecpricefixed/elecprice_marketprice_amt_kwh"),
    ),
    (
        "elecprice/provider_settings/ElecPriceImport/import_file_path",
        Mapping::Rename("elecprice/elecpriceimport/import_file_path"),
    ),
    (
        "elecprice/provider_settings/ElecPriceImport/import_json",
        Mapping::Rename("elecprice/elecpriceimport/import_json"),
    ),
    (
        "elecprice/provider_settings/import_file_path",
        Mapping::Rename("elecprice/elecpriceimport/import_file_path"),
    ),
    (
        "elecprice/provider_settings/import_json",
        Mapping::Rename("elecprice/elecpriceimport/import_json"),
    ),
    (
        "feedintariff/feedintarifffixed/feed_in_tariff_kwh",
        Mapping::Transform(
            "feedintariff/feedintarifffixed/feed_in_tariff_amt_kwh",
            Transform::FeedInTariff,
        ),
    ),
    (
        "feedintariff/provider_settings/FeedInTariffFixed/feed_in_tariff_kwh",
        Mapping::Transform(
            "feedintariff/feedintarifffixed/feed_in_tariff_amt_kwh",
            Transform::FeedInTariff,
        ),
    ),
    (
        "feedintariff/provider_settings/FeedInTariffImport/import_file_path",
        Mapping::Rename("feedintariff/feedintariffimport/import_file_path"),
    ),
    (
        "feedintariff/provider_settings/FeedInTariffImport/import_json",
        Mapping::Rename("feedintariff/feedintariffimport/import_json"),
    ),
    (
        "general/data_folder_path",
        Mapping::KeepDefault("general/data_folder_path"),
    ),
    (
        "load/provider_settings/LoadAkkudoktor/loadakkudoktor_year_energy_kwh",
        Mapping::Rename("load/loadakkudoktor/loadakkudoktor_year_energy_kwh"),
    ),
    (
        "load/provider_settings/loadakkudoktor_year_energy",
        Mapping::Rename("load/loadakkudoktor/loadakkudoktor_year_energy_kwh"),
    ),
    (
        "load/loadvrm/load_vrm_idsite",
        Mapping::Rename("load/vrm/site_id"),
    ),
    (
        "load/loadvrm/load_vrm_token",
        Mapping::Rename("load/vrm/token"),
    ),
    (
        "load/provider_settings/load_vrm_idsite",
        Mapping::Rename("load/vrm/site_id"),
    ),
    (
        "load/provider_settings/load_vrm_token",
        Mapping::Rename("load/vrm/token"),
    ),
    (
        "load/provider_settings/LoadVrm/load_vrm_idsite",
        Mapping::Rename("load/vrm/site_id"),
    ),
    (
        "load/provider_settings/LoadVrm/load_vrm_token",
        Mapping::Rename("load/vrm/token"),
    ),
    (
        "load/provider_settings/LoadImport/import_file_path",
        Mapping::Rename("load/loadimport/import_file_path"),
    ),
    (
        "load/provider_settings/LoadImport/import_json",
        Mapping::Rename("load/loadimport/import_json"),
    ),
    (
        "load/provider_settings/import_file_path",
        Mapping::Rename("load/loadimport/import_file_path"),
    ),
    (
        "load/provider_settings/import_json",
        Mapping::Rename("load/loadimport/import_json"),
    ),
    ("logging/level", Mapping::Rename("logging/console_level")),
    ("logging/root_level", Mapping::Drop),
    (
        "measurement/load0_name",
        Mapping::Rename("measurement/load_emr_keys/0"),
    ),
    (
        "measurement/load1_name",
        Mapping::Rename("measurement/load_emr_keys/1"),
    ),
    (
        "measurement/load2_name",
        Mapping::Rename("measurement/load_emr_keys/2"),
    ),
    (
        "measurement/load3_name",
        Mapping::Rename("measurement/load_emr_keys/3"),
    ),
    (
        "measurement/load4_name",
        Mapping::Rename("measurement/load_emr_keys/4"),
    ),
    ("optimization/interval", Mapping::Drop),
    (
        "optimization/ev_available_charge_rates_percent",
        Mapping::Transform(
            "devices/electric_vehicles/ev0/charge_rates",
            Transform::Percent,
        ),
    ),
    (
        "pvforecast/provider_settings/PVForecastVrm/pvforecast_vrm_token",
        Mapping::Rename("pvforecast/vrm/token"),
    ),
    (
        "pvforecast/provider_settings/PVForecastVrm/pvforecast_vrm_idsite",
        Mapping::Rename("pvforecast/vrm/site_id"),
    ),
    (
        "pvforecast/provider_settings/load_vrm_idsite",
        Mapping::Rename("pvforecast/vrm/site_id"),
    ),
    (
        "pvforecast/provider_settings/load_vrm_token",
        Mapping::Rename("pvforecast/vrm/token"),
    ),
    (
        "pvforecast/provider_settings/PVForecastPVNode/api_key",
        Mapping::Rename("pvforecast/pvnode/api_key"),
    ),
    (
        "pvforecast/provider_settings/PVForecastPVNode/site_id",
        Mapping::Rename("pvforecast/pvnode/site_id"),
    ),
    (
        "pvforecast/provider_settings/PVForecastPVNode/forecast_days",
        Mapping::Rename("pvforecast/pvnode/forecast_days"),
    ),
    (
        "pvforecast/provider_settings/PVForecastForecastSolar/api_key",
        Mapping::Rename("pvforecast/forecastsolar/api_key"),
    ),
    (
        "pvforecast/provider_settings/PVForecastSolcast/api_key",
        Mapping::Rename("pvforecast/solcast/api_key"),
    ),
    (
        "pvforecast/provider_settings/PVForecastSolcast/site_id",
        Mapping::Rename("pvforecast/solcast/site_id"),
    ),
    (
        "pvforecast/provider_settings/PVForecastImport/import_file_path",
        Mapping::Rename("pvforecast/pvforecastimport/import_file_path"),
    ),
    (
        "pvforecast/provider_settings/PVForecastImport/import_json",
        Mapping::Rename("pvforecast/pvforecastimport/import_json"),
    ),
    (
        "pvforecast/provider_settings/import_file_path",
        Mapping::Rename("pvforecast/pvforecastimport/import_file_path"),
    ),
    (
        "pvforecast/provider_settings/import_json",
        Mapping::Rename("pvforecast/pvforecastimport/import_json"),
    ),
    (
        "weather/provider_settings/WeatherImport/import_file_path",
        Mapping::Rename("weather/weatherimport/import_file_path"),
    ),
    (
        "weather/provider_settings/WeatherImport/import_json",
        Mapping::Rename("weather/weatherimport/import_json"),
    ),
    (
        "weather/provider_settings/import_file_path",
        Mapping::Rename("weather/weatherimport/import_file_path"),
    ),
    (
        "weather/provider_settings/import_json",
        Mapping::Rename("weather/weatherimport/import_json"),
    ),
];

/// `float(v)` of a JSON value.
fn float_of(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(int) => int
            .to_f64()
            .ok_or_else(|| raised("OverflowError", "int too large to convert to float")),
        Value::Float(float) => Ok(*float),
        Value::Str(text) => eos_time::pystr::float(text).map_err(|e| value_error(e.message)),
        other => Err(raised(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

/// `[x / 100 for x in v] if max(v, default=0) > 1 else v`: the defaults of 0.1.0 were
/// fractions already, despite the name.
fn percent_of(value: &Value) -> Result<Value, Error> {
    let items: Vec<Value> = match value {
        Value::List(items) | Value::Tuple(items) => items.clone(),
        Value::Str(text) => text.chars().map(|c| Value::Str(c.to_string())).collect(),
        Value::Dict(dict) => dict.iter().map(|(k, _)| k.clone()).collect(),
        other => {
            return Err(raised(
                "TypeError",
                format!("'{}' object is not iterable", other.type_name()),
            ));
        }
    };
    let greater = |a: &Value, b: &Value| try_py_compare(a, b, CompareOp::Gt).map_err(Error::Raised);
    let mut highest = None;
    for item in &items {
        highest = match highest {
            Some(highest) if !greater(item, highest)? => Some(highest),
            _ => Some(item),
        };
    }
    if !greater(highest.unwrap_or(&Value::from(0)), &Value::from(1))? {
        return Ok(value.clone());
    }
    items
        .iter()
        .map(|item| match item {
            Value::Bool(_) | Value::Int(_) | Value::Float(_) => {
                Ok(Value::Float(float_of(item)? / 100.0))
            }
            other => Err(raised(
                "TypeError",
                format!(
                    "unsupported operand type(s) for /: '{}' and 'int'",
                    other.type_name()
                ),
            )),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::List)
}

/// `_get_json_nested_value(data, path)`.
#[must_use]
pub fn get_json_nested_value<'a>(data: &'a Dict, path: &str) -> Option<&'a Value> {
    let mut current: &Value = data.get_str(path.trim_matches('/').split('/').next()?)?;
    for part in path.trim_matches('/').split('/').skip(1) {
        current = match current {
            Value::List(items) => {
                let index = eos_time::pystr::int(part).ok()?;
                let index = index.to_i64()?;
                let len = i64::try_from(items.len()).ok()?;
                let position = if index < 0 { index + len } else { index };
                items.get(usize::try_from(position).ok()?)?
            }
            Value::Dict(dict) => dict.get_str(part)?,
            _ => return None,
        };
    }
    Some(current)
}

/// `_MEANINGFUL_EMPTY_LISTS`: the battery rates, where an empty list controls the plan.
const MEANINGFUL_EMPTY_LISTS: [&str; 2] = ["discharge_rates", "grid_export_rates"];

/// `_MEANINGFUL_EMPTY_WINDOWS`: an empty sequence of time windows never allows a run, a
/// missing one always does. Without its default, the empty list of windows, the sequence is
/// an empty dict.
const MEANINGFUL_EMPTY_WINDOWS: [&str; 3] = [
    "time_windows",
    "cycle_time_windows",
    "reserve_soc_time_windows",
];

/// `_SWITCHED_OFF_BY_NULL`: the settings (section, field) whose null switches something off
/// that is on by default.
const SWITCHED_OFF_BY_NULL: [(&str, &str); 5] = [
    ("database", "autosave_interval_sec"),
    ("database", "compaction_interval_sec"),
    ("measurement", "emr_max_gap_seconds"),
    ("thermal", "electric_power_block_seconds"),
    ("measurement", "historic_hours"),
];

/// `_is_meaningful(path, value)`: whether an empty value of the setting at a path, the
/// `prefix` and its key, differs from a missing one.
fn is_meaningful(prefix: Option<&str>, key: &str, value: &Value) -> bool {
    let name = key.rsplit('/').next().unwrap_or(key);
    match value {
        Value::None => prefix.is_some_and(|prefix| {
            format!("{prefix}{key}")
                .split_once('/')
                .is_some_and(|setting| SWITCHED_OFF_BY_NULL.contains(&setting))
        }),
        Value::List(items) if items.is_empty() => MEANINGFUL_EMPTY_LISTS.contains(&name),
        Value::Dict(items) if items.is_empty() => MEANINGFUL_EMPTY_WINDOWS.contains(&name),
        _ => true,
    }
}

/// `remove_empty(obj)` of all settings: the empty ones pruned, except those where empty
/// differs from missing. The levels are walked with a stack of their own.
#[must_use]
pub fn remove_empty(obj: Value) -> Value {
    /// `path` ends with a `/` unless it is empty, as in Python; the items of a list have the
    /// path of the list. `None` is a path longer than the ones [`is_meaningful`] looks for.
    type Prefix = Option<String>;
    enum Level {
        Dict(std::vec::IntoIter<(Value, Value)>, Dict, Option<Value>),
        List(std::vec::IntoIter<Value>, Vec<Value>),
    }
    fn empty(value: &Value) -> bool {
        match value {
            Value::None => true,
            Value::Dict(dict) => dict.is_empty(),
            Value::List(items) => items.is_empty(),
            _ => false,
        }
    }
    let longest = SWITCHED_OFF_BY_NULL
        .iter()
        .map(|(section, name)| section.len() + 1 + name.len())
        .max()
        .unwrap_or(0);
    let mut stack: Vec<(Level, Prefix)> = Vec::new();
    let mut next = Some((obj, Some(String::new())));
    let mut done: Option<Value> = None;
    loop {
        if let Some((value, path)) = next.take() {
            match value {
                Value::Dict(dict) => stack.push((
                    Level::Dict(dict.into_pairs().into_iter(), Dict::new(), None),
                    path,
                )),
                Value::List(items) => {
                    stack.push((Level::List(items.into_iter(), Vec::new()), path));
                }
                other => done = Some(other),
            }
        }
        let Some((level, path)) = stack.last_mut() else {
            return done.unwrap_or(Value::None);
        };
        if let Some(value) = done.take() {
            match level {
                Level::Dict(_, out, pending) => {
                    if let Some(k) = pending.take()
                        && is_meaningful(path.as_deref(), &k.str(), &value)
                    {
                        out.insert(k, value);
                    }
                }
                Level::List(_, out) => {
                    if !empty(&value) {
                        out.push(value);
                    }
                }
            }
        }
        match level {
            Level::Dict(items, _, pending) => {
                if let Some((k, v)) = items.next() {
                    let path = path.as_ref().map(|path| format!("{path}{}/", k.str()));
                    next = Some((v, path.filter(|path| path.len() <= longest)));
                    *pending = Some(k);
                    continue;
                }
            }
            Level::List(items, _) => {
                if let Some(v) = items.next() {
                    next = Some((v, path.clone()));
                    continue;
                }
            }
        }
        done = match stack.pop() {
            Some((Level::Dict(_, out, _), _)) => Some(Value::Dict(out)),
            Some((Level::List(_, out), _)) => Some(Value::List(out)),
            None => None,
        };
    }
}

/// The model class a field annotation holds, as `_unwrap_model_type` finds it: the model
/// itself, the first one of the members of a union, of the arguments of a generic (also
/// the key and value types of a dict).
fn unwrap_model_type(annotation: &Type) -> Option<Arc<ModelClass>> {
    let mut stack: Vec<&Type> = vec![annotation];
    // Depth-first in the order of the arguments.
    while let Some(ty) = stack.pop() {
        match ty {
            Type::Model(class) => return Some(Arc::clone(class)),
            Type::Optional(inner)
            | Type::List(inner)
            | Type::TupleOf(inner)
            | Type::Set(inner)
            | Type::FrozenSet(inner)
            | Type::Annotated(inner, _)
            | Type::Bare(inner) => stack.push(inner),
            Type::Union(members) | Type::Tuple(members) => {
                stack.extend(members.iter().rev());
            }
            Type::Dict(k, v) => {
                stack.push(v);
                stack.push(k);
            }
            _ => {}
        }
    }
    None
}

/// The annotation of a field as `FieldInfo.annotation` holds it: without `Annotated`.
fn field_annotation(annotation: &Type) -> &Type {
    let mut ty = annotation;
    while let Type::Annotated(inner, _) = ty {
        ty = inner;
    }
    ty
}

/// `_strip_computed_fields(data, model)`: the computed fields of the model hierarchy
/// removed from the data. It follows the declared models, not the data.
#[must_use]
pub fn strip_computed_fields(data: &Value, model: &Arc<ModelClass>) -> Value {
    let Value::Dict(dict) = data else {
        return data.clone();
    };
    let mut cleaned = dict.clone();
    for computed in &model.computed {
        cleaned.remove(&key(&computed.name));
    }
    for field in &model.fields {
        let Some(value) = cleaned.get_str(&field.name).cloned() else {
            continue;
        };
        let annotation = field_annotation(&field.annotation);
        if let (Type::Dict(_, entry), Value::Dict(entries)) = (annotation, &value) {
            if let Some(entry_type) = unwrap_model_type(entry) {
                let mut stripped = Dict::new();
                for (k, entry) in entries.iter() {
                    stripped.insert(k.clone(), strip_computed_fields(entry, &entry_type));
                }
                cleaned.insert(key(&field.name), Value::Dict(stripped));
            }
            continue;
        }
        if let Some(nested) = unwrap_model_type(annotation)
            && matches!(value, Value::Dict(_))
        {
            cleaned.insert(key(&field.name), strip_computed_fields(&value, &nested));
            continue;
        }
        if let Type::List(item) = annotation
            && let Some(nested) = unwrap_model_type(item)
            && let Value::List(items) = &value
        {
            let stripped = items
                .iter()
                .map(|v| {
                    if matches!(v, Value::Dict(_)) {
                        strip_computed_fields(v, &nested)
                    } else {
                        v.clone()
                    }
                })
                .collect();
            cleaned.insert(key(&field.name), Value::List(stripped));
        }
    }
    Value::Dict(cleaned)
}

/// The class of the model a field of `class` holds (`Optional`, a dict of models).
#[must_use]
pub fn field_model(class: &ModelClass, name: &str) -> Option<Arc<ModelClass>> {
    class
        .fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| unwrap_model_type(&f.annotation))
}

/// What a migration did besides its result, which Python logs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Migration {
    /// `mapped_count`.
    pub mapped_count: usize,
    /// `auto_count`.
    pub auto_count: usize,
    /// `skipped_paths`.
    pub skipped_paths: Vec<String>,
}

/// A `SettingsEOSDefaults` being migrated into.
struct Target<'a> {
    instance: Value,
    store: PrivateStore,
    classes: &'a Classes,
}

impl Target<'_> {
    fn set(&mut self, path: &str, value: &Value) -> Result<(), Error> {
        set_nested_value_detailed(&mut self.instance, &mut self.store, path, value)
    }

    fn get(&self, path: &str) -> Option<Value> {
        eos_coremodel::pydantic::get_nested_value(&self.instance, path).ok()
    }
}

/// `_migrate_matching_fields(source, target_model, migrated_source_paths, skipped_paths)`,
/// walked with a stack: the number of fields migrated.
fn migrate_matching_fields(
    source: &Dict,
    target: &mut Target<'_>,
    migrated: &[String],
    skipped: &mut Vec<String>,
) -> usize {
    let mut count = 0;
    type Level<'a> = (Vec<(&'a Value, &'a Value)>, usize, String);
    let mut stack: Vec<Level<'_>> = vec![(source.iter().collect(), 0, String::new())];
    while let Some((items, at, prefix)) = stack.last_mut() {
        let Some(&(k, value)) = items.get(*at) else {
            stack.pop();
            continue;
        };
        *at += 1;
        let full_path = format!("{prefix}/{}", k.str()).trim_matches('/').to_owned();
        if migrated.contains(&full_path) {
            continue;
        }
        if let Value::Dict(inner) = value
            && !inner.iter().any(|(k, _)| k.str().contains('/'))
        {
            stack.push((inner.iter().collect(), 0, full_path));
            continue;
        }
        match target.set(&full_path, value) {
            Ok(()) => count += 1,
            Err(_) => skipped.push(full_path),
        }
    }
    count
}

/// `_validation_errors(error, section)`: the setting and the message of each validation
/// error, without the values: one may be a credential. Empty for another error.
fn validation_errors(error: &Error, section: &str) -> Vec<(String, String)> {
    let Error::Validation(validation) = error else {
        return Vec::new();
    };
    validation
        .errors
        .iter()
        .map(|line| {
            let name: Vec<String> = section
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .chain(line.loc.iter().map(crate::error::loc_text))
                .collect();
            (name.join("."), line.kind.message(validation.input_type))
        })
        .collect()
}

/// `_validating_section(section)`: a validation error as `ValueError` that names the
/// settings with their section, any other error as it is.
fn in_section(error: Error, section: &str) -> Error {
    let errors = validation_errors(&error, section);
    if errors.is_empty() {
        return error;
    }
    let lines: Vec<String> = errors
        .into_iter()
        .map(|(name, message)| format!("{name}: {message}"))
        .collect();
    value_error(lines.join("\n"))
}

/// The settings of the environment (env, dotenv), the highest priority first, next to the
/// data to migrate: they may name another site (`overrides` of `migrate_config_data`).
#[derive(Debug, Clone, Copy)]
pub enum Environment<'a> {
    /// They override the data, as they do those of the configuration file.
    Overrides(&'a [&'a Dict]),
    /// The data overrides them, as a backup does: they only supply a missing site.
    Supplies(&'a [&'a Dict]),
}

/// `_site_settings(config_data, overrides)`: general settings with the site (time zone)
/// that applies to the migrated data.
fn site_settings(
    classes: &Classes,
    config_data: &Dict,
    environment: Environment<'_>,
) -> Result<Value, Error> {
    let sources: Vec<&Dict> = match environment {
        Environment::Overrides(above) => above.iter().copied().chain([config_data]).collect(),
        Environment::Supplies(below) => [config_data]
            .into_iter()
            .chain(below.iter().copied())
            .collect(),
    };
    let mut general = new_instance(&classes.general).map_err(Error::Raised)?;
    for name in ZONE_FIELDS {
        let value = sources
            .iter()
            .find_map(|source| match source.get_str("general") {
                Some(Value::Dict(site)) => site.get_str(name),
                _ => None,
            });
        let Some(value) = value else { continue };
        match model::setattr(&mut general, name, value.clone()) {
            Ok(()) => {}
            // The migration skips such a value as well: the default applies.
            Err(error) if crate::error::is_value_error(&error) => {
                let messages: Vec<String> = validation_errors(&error, "")
                    .into_iter()
                    .map(|(_, message)| message)
                    .collect();
                eos_log::warning!(
                    "config.configmigrate",
                    "Invalid value of 'general/{name}' ignored: {}",
                    messages.join("; ")
                );
            }
            Err(error) => return Err(error),
        }
    }
    Ok(general)
}

/// `migrate_config_data(config_data, overrides, reject_invalid)`: the settings of the
/// current version, a `SettingsEOSDefaults`, and what the migration did. `version` is
/// `__version__`. Device times without a zone are local time at the site of the migrated
/// settings. An invalid value of a setting is left out with a warning, or an error with
/// `reject_invalid`; keys that are no settings are always left out.
///
/// # Errors
///
/// `AttributeError` for data that is no object, the `ValueError` of planning settings,
/// devices or (with `reject_invalid`) other values that are not valid, what the final
/// validation raises.
pub fn migrate_config_data(
    classes: &Classes,
    config_data: &Value,
    version: &str,
    environment: Environment<'_>,
    reject_invalid: bool,
) -> Result<(Value, Migration), Error> {
    let Value::Dict(data) = config_data else {
        return Err(raised(
            "AttributeError",
            format!(
                "'{}' object has no attribute 'get'",
                config_data.type_name()
            ),
        ));
    };
    let site = Arc::new(GeneralOf(site_settings(classes, data, environment)?));
    eos_commonsettings::runtime::validating_with(Some(site), || {
        migrate_at_site(classes, data.clone(), version, reject_invalid)
    })
}

/// `_migrate_config_data(config_data, reject_invalid)`: the migration within the context of
/// its site.
fn migrate_at_site(
    classes: &Classes,
    mut data: Dict,
    version: &str,
    reject_invalid: bool,
) -> Result<(Value, Migration), Error> {
    let mut migrated: Vec<String> = Vec::new();
    let mut stats = Migration::default();
    let pv_settings =
        eos_providersettings::prediction::pvforecastakkudoktorlocal::normalize_akkudoktor_settings(
            data.get_str("pvforecast").unwrap_or(&Value::None),
        )
        .map_err(|e| from_fn(e, "PVForecastCommonSettings"))?;
    if let Value::Dict(_) = pv_settings {
        data.insert(key("pvforecast"), pv_settings.clone());
    }
    let data = migrate_config_entity_device_positions(data);
    let data = convert_devices_before_profiles(data)?;
    let data = key_maps_by_id(data)?;

    let mut target = Target {
        instance: new_instance(&classes.settings_eos_defaults).map_err(Error::Raised)?,
        store: PrivateStore::new(),
        classes,
    };
    if let Some(Value::Dict(optimization)) = data.get_str("optimization") {
        let genetic0 = optimization.get_str("genetic0");
        if optimization
            .get_str("algorithm")
            .is_some_and(|a| py_eq(a, &Value::from("GENETIC0")))
            && matches!(genetic0, Some(Value::Dict(g)) if g.get_str("horizon_hours").is_some())
        {
            eos_log::warning!(
                "config.configmigrate",
                "optimization.genetic0.horizon_hours is not used as planning horizon: GENETIC0 \
                 planned up to the end of the forecasts, and the value only limited the \
                 charging of the vehicle. Set optimization.horizon_hours to change the planning \
                 horizon."
            );
        }
        let planning = model::model_validate(
            eos_commonsettings::optimization::optimization_common_settings(),
            &Value::Dict(optimization.clone()),
            None,
        )
        .map_err(|e| in_section(e, "optimization"))?;
        target.set("optimization", &planning)?;
        migrated.push("optimization".into());
        stats.mapped_count += 1;
    }
    if let Value::Dict(pv) = &pv_settings
        && let Some(akkudoktor) = pv.get_str("akkudoktor")
    {
        let class = classes
            .section("pvforecast")
            .and_then(|pvforecast| field_model(pvforecast, "akkudoktor"))
            .ok_or_else(|| raised("AttributeError", "PVForecastCommonSettings.akkudoktor"))?;
        let local = model::model_validate(&class, akkudoktor, None)
            .map_err(|e| in_section(e, "pvforecast/akkudoktor"))?;
        target.set("pvforecast/akkudoktor", &local)?;
        migrated.push("pvforecast/akkudoktor".into());
        stats.mapped_count += 1;
    }
    for path in [
        "measurement/channels",
        "presence/zones",
        "thermal/zones",
        "devices/heat_sources",
    ] {
        if let Some(value) = get_json_nested_value(&data, path)
            && !matches!(value, Value::None)
        {
            let section = path.split('/').next().unwrap_or(path);
            target
                .set(path, value)
                .map_err(|e| in_section(e, section))?;
            migrated.push(path.into());
            stats.mapped_count += 1;
        }
    }

    for (old_path, mapping) in MIGRATION_MAP {
        let stripped = old_path.trim_matches('/').to_owned();
        let (new_path, transform) = match mapping {
            Mapping::Drop => {
                migrated.push(stripped);
                continue;
            }
            Mapping::Rename(path) | Mapping::KeepDefault(path) => (path.to_owned(), None),
            Mapping::Transform(path, transform) => (path.to_owned(), Some(transform)),
        };
        let old_value = match get_json_nested_value(&data, old_path) {
            Some(value) if !matches!(value, Value::None) => value.clone(),
            _ => {
                migrated.push(stripped);
                stats.mapped_count += 1;
                continue;
            }
        };
        let result = apply_mapping(&mut target, old_path, &new_path, transform, &old_value);
        match result {
            Ok(()) => {
                migrated.push(stripped);
                stats.mapped_count += 1;
            }
            Err(error) => {
                if DEVICE_KEY_PREFIXES
                    .iter()
                    .any(|(group, _)| old_path == format!("devices/{group}"))
                {
                    // Never lose the limits of the devices: no migration at all.
                    return Err(in_section(error, "devices"));
                }
                // The message of another error may hold the value, which may be a credential.
                let messages: Vec<String> = validation_errors(&error, "")
                    .into_iter()
                    .map(|(_, message)| message)
                    .collect();
                let reason = if messages.is_empty() {
                    "The value is not valid.".to_owned()
                } else {
                    messages.join("; ")
                };
                if reject_invalid {
                    return Err(value_error(format!(
                        "{}: {reason}",
                        old_path.replace('/', ".")
                    )));
                }
                eos_log::warning!(
                    "config.configmigrate",
                    "Failed mapped migration '{old_path}' -> '{new_path}': {reason}"
                );
            }
        }
    }

    stats.auto_count +=
        migrate_matching_fields(&data, &mut target, &migrated, &mut stats.skipped_paths);
    // A path that is no setting of this version: nothing is lost with it.
    let mut rejected: Vec<&String> = stats
        .skipped_paths
        .iter()
        .filter(|path| {
            eos_coremodel::pydantic::validate_path_structure(&target.instance, path).is_ok()
        })
        .collect();
    if reject_invalid && !rejected.is_empty() {
        target.instance = with_rejected_values(classes, &target.instance, &data, &rejected)?;
        rejected.clear();
    }
    model::model_validate(&classes.settings_eos_defaults, &target.instance, None)?;
    if let Err(error) = target.set("general/version", &Value::from(version)) {
        eos_log::warning!(
            "config.configmigrate",
            "Could not set version on new configuration model: {}",
            text_without_values(&error)
        );
    }
    if !stats.skipped_paths.is_empty() {
        eos_log::debug!(
            "config.configmigrate",
            "Skipped paths: {}",
            stats.skipped_paths.join(", ")
        );
    }
    for path in rejected {
        // Without the value: it may be a credential.
        eos_log::warning!(
            "config.configmigrate",
            "The value of '{path}' in the configuration file is not valid any more and was \
                 left out. Set it again."
        );
    }
    Ok((target.instance, stats))
}

/// `_with_rejected_values(settings, config_data, paths)`: the migrated settings with the
/// values that could not be set one by one. Some values are only valid together, e.g. a
/// switch and what it needs, so all of them are validated at once.
///
/// # Errors
///
/// The `ValidationError` of the settings with the values.
fn with_rejected_values(
    classes: &Classes,
    settings: &Value,
    config_data: &Dict,
    paths: &[&String],
) -> Result<Value, Error> {
    let options = eos_pydantic::serialize::DumpOptions {
        exclude_defaults: true,
        exclude_computed_fields: true,
        ..eos_pydantic::serialize::DumpOptions::default()
    };
    let mut data = eos_pydantic::serialize::model_dump(settings, &options)
        .map_err(|e| raised(e.class, e.message))?;
    for path in paths {
        let Some(value) = get_json_nested_value(config_data, path) else {
            continue;
        };
        if matches!(value, Value::None) {
            continue; // Not set, the default applies
        }
        let mut section = &mut data;
        let (parents, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        for parent in parents.split('/').filter(|parent| !parent.is_empty()) {
            let Value::Dict(fields) = section else { break };
            if !matches!(fields.get_str(parent), Some(Value::Dict(_))) {
                fields.insert(key(parent), Value::Dict(Dict::new()));
            }
            section = match fields.get_mut(&key(parent)) {
                Some(member) => member,
                None => return Err(raised("KeyError", parent)),
            };
        }
        if let Value::Dict(fields) = section {
            fields.insert(key(name), value.clone());
        }
    }
    model::model_validate(&classes.settings_eos_defaults, &data, None)
}

/// One entry of `MIGRATION_MAP` with a value.
fn apply_mapping(
    target: &mut Target<'_>,
    old_path: &str,
    new_path: &str,
    transform: Option<Transform>,
    old_value: &Value,
) -> Result<(), Error> {
    let value = match transform {
        None => old_value.clone(),
        Some(Transform::OnlyList) => match old_value {
            Value::List(_) => old_value.clone(),
            _ => Value::None,
        },
        Some(Transform::ConfigEntityIds) => migrate_config_entity_ids(old_value),
        Some(Transform::Devices(prefix, migrate)) => {
            list_to_device_dict(prefix, migrate, old_value)?
        }
        Some(Transform::FeedInTariff) => {
            let window = Dict::from_str_pairs(vec![
                ("start_time".into(), Value::from("00:00")),
                ("end_time".into(), Value::from("00:00")),
                ("value".into(), Value::Float(float_of(old_value)?)),
            ]);
            Value::Dict(Dict::from_str_pairs(vec![(
                "windows".into(),
                Value::List(vec![Value::Dict(window)]),
            )]))
        }
        Some(Transform::Percent) => percent_of(old_value)?,
    };
    let mut new_path = new_path.to_owned();
    if old_path == "optimization/ev_available_charge_rates_percent" {
        let vehicles = target
            .get("devices/electric_vehicles")
            .unwrap_or(Value::None);
        let vehicles = if truthy(&vehicles) {
            vehicles
        } else {
            let vehicle = model::model_validate(
                &target.classes.battery,
                &Value::Dict(Dict::from_str_pairs(vec![(
                    "device_id".into(),
                    Value::from("ev0"),
                )])),
                None,
            )?;
            let vehicles = Value::Dict(Dict::from_str_pairs(vec![("ev0".into(), vehicle)]));
            set_attribute(target, "devices", "electric_vehicles", vehicles.clone())?;
            vehicles
        };
        let device_id = match &vehicles {
            Value::Dict(dict) => dict.iter().next().map(|(k, _)| k.str()),
            _ => None,
        }
        .ok_or_else(|| raised("StopIteration", ""))?;
        new_path = format!("devices/electric_vehicles/{device_id}/charge_rates");
    }
    target.set(&new_path, &value)
}

/// `instance.<section>.<name> = value`, validated as the assignment validates it.
fn set_attribute(
    target: &mut Target<'_>,
    section: &str,
    name: &str,
    value: Value,
) -> Result<(), Error> {
    let Value::Model(instance) = &mut target.instance else {
        return Err(raised("TypeError", "the settings are no model"));
    };
    let mut section_value = instance
        .get(section)
        .cloned()
        .ok_or_else(|| raised("AttributeError", section.to_owned()))?;
    model::setattr(&mut section_value, name, value)?;
    model::setattr(&mut target.instance, section, section_value)
}

/// `migrate_file_data(config_data, overrides)`: the content of a configuration file,
/// migrated, as the JSON data of the settings without computed fields, defaults and `None`.
/// `overrides` override the file when it is loaded (environment, dotenv), the highest
/// priority first.
///
/// # Errors
///
/// `MigrationError` with what [`migrate_config_data`] or the dump raised.
pub fn migrate_file_data(
    classes: &Classes,
    config_data: &Value,
    version: &str,
    overrides: &[&Dict],
) -> Result<Value, Error> {
    let stripped = strip_computed_fields(config_data, &classes.settings_eos_defaults);
    migrate_config_data(
        classes,
        &stripped,
        version,
        Environment::Overrides(overrides),
        false,
    )
    .and_then(|(settings, _)| Ok(remove_empty(settings_file_data(&settings)?)))
    .map_err(|error| {
        raised(
            MIGRATION_ERROR,
            format!(
                "The configuration file could not be migrated: {}",
                text_without_values(&error)
            ),
        )
    })
}

/// `settings_file_data(settings)`: settings as JSON data for a configuration file, without
/// computed fields, defaults and `None`, except for a `None` that switches something off
/// that is on by default.
///
/// # Errors
///
/// The `PydanticSerializationError` of the dump.
pub fn settings_file_data(settings: &Value) -> Result<Value, Error> {
    let mut data = settings_json_data(settings)?;
    if let Value::Dict(root) = &mut data {
        for (section, name) in SWITCHED_OFF_BY_NULL {
            let value =
                crate::base::attr(settings, section).and_then(|s| crate::base::attr(s, name));
            if matches!(value, Some(Value::None)) {
                setdefault(root, section, Value::Dict(Dict::new()));
                if let Some(Value::Dict(fields)) = root.get_mut(&key(section)) {
                    fields.insert(key(name), Value::None);
                }
            }
        }
    }
    Ok(data)
}

/// `json.loads(model.model_dump_json(exclude_computed_fields=True, exclude_defaults=True,
/// exclude_none=True, by_alias=True))`.
///
/// # Errors
///
/// The `PydanticSerializationError` of the dump.
pub fn settings_json_data(settings: &Value) -> Result<Value, Error> {
    let options = eos_pydantic::serialize::DumpOptions {
        by_alias: true,
        exclude_defaults: true,
        exclude_none: true,
        exclude_computed_fields: true,
        ..eos_pydantic::serialize::DumpOptions::default()
    };
    eos_pydantic::serialize::model_dump_json_mode(settings, &options)
        .map_err(|e| raised(e.class, e.message))
}

/// The data of the text of a settings file.
///
/// # Errors
///
/// Those of [`Files::read_json`] for a text that is no JSON.
pub(crate) fn settings_file(text: &str) -> Result<Value, Error> {
    let mut data = eos_settings::pyjson::loads(text).map_err(|e| from_settings(e.into()))?;
    // Applied only to settings files, including backups and current-version
    // files. Live API and environment values still require a valid provider.
    if let Value::Dict(root) = &mut data
        && let Some(Value::Dict(database)) = root.get_mut(&key("database"))
        && let Some(provider) = database.get_mut(&key("provider"))
        && provider.as_str_like() == Some("LMDB")
    {
        *provider = Value::from("SQLite");
        eos_log::warning!("config.configmigrate", "{}", STORAGE_UPGRADE);
    }
    name_distributions(&mut data);
    Ok(data)
}

/// Name the kind of each heat distribution of a room. Earlier versions left it out of the
/// file, as it is the default of its class, and could not read the file again.
fn name_distributions(data: &mut Value) {
    fn child<'a>(value: &'a mut Value, name: &str) -> Option<&'a mut Value> {
        match value {
            Value::Dict(dict) => dict.get_mut(&key(name)),
            _ => None,
        }
    }
    let Some(Value::Dict(zones)) = child(data, "thermal").and_then(|t| child(t, "zones")) else {
        return;
    };
    let names: Vec<Value> = zones.iter().map(|(name, _)| name.clone()).collect();
    for name in names {
        let Some(Value::Dict(distribution)) = zones
            .get_mut(&name)
            .and_then(|zone| child(zone, "distribution"))
        else {
            continue;
        };
        let kind = if distribution.get_str("air_capacity_j_per_k").is_some() {
            "air"
        } else if distribution.get_str("water_capacity_j_per_k").is_some() {
            "water"
        } else if distribution.is_empty() {
            "direct"
        } else {
            continue;
        };
        if distribution.get_str("kind").is_none() {
            distribution.insert(key("kind"), Value::from(kind));
        }
    }
}

/// Bound the bytes read before decoding a configuration or its backup. Even the
/// unstripped example is under 16 KiB, leaving room for large device collections.
pub const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;

/// Apply the same limit on save so EOS can reload its own output.
pub(crate) fn check_config_size(path: &str, size: u64) -> Result<(), Error> {
    if size > MAX_CONFIG_BYTES {
        return Err(value_error(format!(
            "Configuration file exceeds {MAX_CONFIG_BYTES} bytes: {path}"
        )));
    }
    Ok(())
}

/// Where the files of the configuration are: relative names count from `cwd`.
#[derive(Debug, Clone)]
pub struct Files {
    /// `Path.cwd()`.
    pub cwd: PathBuf,
}

/// Safe startup diagnostic for a retired provider in a saved configuration.
pub const STORAGE_UPGRADE: &str = "Saved database selection changed to SQLite. Previous database and learning files were left untouched.";

impl Files {
    /// The name the system gets for `path`.
    #[must_use]
    pub fn on_disk(&self, path: &str) -> PathBuf {
        eos_settings::json::on_disk(&self.cwd, path)
    }

    /// `open(path, encoding="utf-8").read()` (universal newlines).
    ///
    /// # Errors
    ///
    /// The `OSError` of `open` and `read`, `UnicodeDecodeError`, or a `ValueError` for
    /// a stream or a file larger than [`MAX_CONFIG_BYTES`].
    pub fn read_text(&self, path: &str) -> Result<String, Error> {
        let bytes = self.read_bytes(path)?;
        let text = eos_settings::json::decode_utf8(&bytes).map_err(from_settings)?;
        Ok(eos_settings::json::universal_newlines(&text))
    }

    /// `json.load(open(path, encoding="utf-8"))`.
    ///
    /// # Errors
    ///
    /// As [`Files::read_text`], and what `json.loads` raises.
    pub fn read_json(&self, path: &str) -> Result<Value, Error> {
        settings_file(&self.read_text(path)?)
    }

    /// `Path(path).exists()`.
    ///
    /// # Errors
    ///
    /// An `OSError` other than "not there".
    pub fn exists(&self, path: &str) -> Result<bool, Error> {
        eos_settings::fs::exists(&self.on_disk(path), OsStr::new(path)).map_err(from_settings)
    }

    /// `shutil.copy2(source, target)` for a backup: the content and the times. Unlike there,
    /// the copy is readable for its owner only, as it can hold credentials, and never replaces
    /// a file: a taken name gets a number (`target-2`). Returns the name of the copy.
    ///
    /// # Errors
    ///
    /// The `OSError` of a step; what was copied until then is removed.
    pub fn back_up(&self, source: &str, target: &str) -> Result<String, Error> {
        let mut input = self.open(OpenOptions::new().read(true), source)?;
        let mut name = target.to_owned();
        let mut number = 1;
        let mut output = loop {
            let created = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.on_disk(&name));
            match created {
                Ok(file) => break file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && number < 1000 => {
                    number += 1;
                    name = format!("{target}-{number}");
                }
                Err(e) => return Err(os_error(&e, &name)),
            }
        };
        let copied = std::io::copy(&mut input, &mut output).and_then(|_| {
            let metadata = input.metadata()?;
            output.set_times(
                std::fs::FileTimes::new()
                    .set_accessed(metadata.accessed()?)
                    .set_modified(metadata.modified()?),
            )
        });
        if let Err(error) = copied {
            let _ = std::fs::remove_file(self.on_disk(&name));
            return Err(os_error2(&error, source, &name));
        }
        Ok(name)
    }

    /// Opens a file of the configuration, which must be a regular one.
    fn open(&self, options: &mut OpenOptions, path: &str) -> Result<std::fs::File, Error> {
        open_regular(options, &self.on_disk(path), path)
    }

    /// `open(path, "rb").read()`, bounded by [`MAX_CONFIG_BYTES`].
    ///
    /// # Errors
    ///
    /// The `OSError` of `open` and `read`, a `ValueError` for a larger file and one that is
    /// no regular file.
    pub fn read_bytes(&self, path: &str) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        let mut bytes = Vec::new();
        // A file can grow meanwhile. Never allocate from its reported size.
        self.open(OpenOptions::new().read(true), path)?
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| os_error(&e, path))?;
        check_config_size(path, bytes.len() as u64)?;
        Ok(bytes)
    }

    /// `path.resolve()`: the file a symbolic link points to.
    fn resolved(&self, path: &str) -> Result<PathBuf, Error> {
        eos_settings::eosconfig::realpath(path, &self.cwd).map_err(from_settings)
    }

    /// `_replace_config_file(config_file, content, backup_file)`: the content written to a
    /// temporary file next to the configuration file, which then replaces it. The new file
    /// keeps the permission bits of the old one, and its owner where possible. A symbolic
    /// link is kept, the file it points to is replaced. A file that can not be replaced (a
    /// single-file bind mount of a container, a read-only folder) is written in place, but
    /// only where there is a backup, from which it is restored if that fails.
    ///
    /// # Errors
    ///
    /// The `OSError` of a step.
    pub fn replace_config_file(
        &self,
        config_file: &str,
        content: &str,
        backup_file: Option<&Path>,
    ) -> Result<(), Error> {
        use std::io::Write;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        check_config_size(config_file, content.len() as u64)?;
        let on_disk = self.resolved(config_file)?;
        let write_in_place = |reason: Error| -> Result<(), Error> {
            let Some(backup) = backup_file else {
                return Err(reason);
            };
            eos_log::debug!(
                "config.configmigrate",
                "Could not replace '{config_file}' ({reason}), writing it in place."
            );
            let mut file = open_regular(OpenOptions::new().write(true), &on_disk, config_file)?;
            if let Err(error) = file
                .set_len(0)
                .and_then(|()| file.write_all(content.as_bytes()))
            {
                copy_content(backup, &backup.to_string_lossy(), &on_disk, config_file)?;
                return Err(os_error(&error, config_file));
            }
            Ok(())
        };
        let parent = on_disk
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let name = on_disk
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A pipe or a device is no configuration file to replace.
        open_regular(OpenOptions::new().read(true), &on_disk, config_file)?;
        let (tmp, mut file) = match temporary_file(&parent, &name) {
            Ok(created) => created,
            Err((error, reason)) => {
                return match error.kind() {
                    std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::ReadOnlyFilesystem => write_in_place(reason),
                    _ => Err(reason),
                };
            }
        };
        let shown = tmp.to_string_lossy().into_owned();
        let result = (|| -> Result<(), Error> {
            file.write_all(content.as_bytes())
                .and_then(|()| file.flush())
                .and_then(|()| file.sync_all())
                .map_err(|e| crate::error::os_error_unnamed(&e))?;
            drop(file);
            let status = std::fs::metadata(&on_disk).map_err(|e| os_error(&e, config_file))?;
            // Only root may give a file away.
            let _ = std::os::unix::fs::chown(&tmp, Some(status.uid()), Some(status.gid()));
            let mode = status.permissions().mode() & 0o7777;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))
                .map_err(|e| os_error(&e, &shown))?;
            if let Err(error) = std::fs::rename(&tmp, &on_disk) {
                return write_in_place(os_error2(&error, &shown, config_file));
            }
            // The new name survives a power failure, as far as the file system can tell.
            if let Ok(folder) = std::fs::File::open(&parent) {
                let _ = folder.sync_all();
            }
            Ok(())
        })();
        match std::fs::remove_file(&tmp) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                result.and(Err(os_error(&error, &shown)))
            }
            _ => result,
        }
    }

    /// `write_config_file(config_file, content)`: the configuration file written, created if
    /// it does not exist. If that fails, the previous content is kept.
    ///
    /// # Errors
    ///
    /// The `OSError` of writing the content.
    pub fn write_config_file(&self, config_file: &str, content: &str) -> Result<(), Error> {
        check_config_size(config_file, content.len() as u64)?;
        if !self.exists(config_file)? {
            // Only its owner may read it, as it can hold credentials.
            let options = &mut OpenOptions::new();
            let mut file = self.open(options.write(true).create(true).mode(0o600), config_file)?;
            let written = file
                .set_len(0)
                .and_then(|()| std::io::Write::write_all(&mut file, content.as_bytes()));
            if let Err(error) = written {
                // The part that was written is no configuration. A symbolic link is kept.
                match std::fs::remove_file(self.resolved(config_file)?) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(os_error(&e, config_file));
                    }
                    _ => return Err(os_error(&error, config_file)),
                }
            }
            return Ok(());
        }
        // Without a writable folder for temporary files, e.g. a container with a read-only
        // root file system: the copy is only needed to write the file in place.
        let folder = TemporaryFolder::new(&self.cwd);
        let backup = folder.as_ref().and_then(|folder| {
            let copy = folder.0.join("config");
            let shown = copy.to_string_lossy().into_owned();
            match copy_content(&self.on_disk(config_file), config_file, &copy, &shown) {
                Ok(()) => Some(copy),
                Err(error) => {
                    eos_log::debug!(
                        "config.configmigrate",
                        "No temporary copy of '{config_file}': {error}"
                    );
                    None
                }
            }
        });
        self.replace_config_file(config_file, content, backup.as_deref())
    }
}

/// [`eos_settings::fs::open_regular`] with the errors of the configuration.
fn open_regular(
    options: &mut OpenOptions,
    path: &Path,
    shown: &str,
) -> Result<std::fs::File, Error> {
    eos_settings::fs::open_regular(options, path).map_err(|e| match e.raw_os_error() {
        Some(_) => os_error(&e, shown),
        None => value_error(format!("Expected a regular configuration file: {shown}")),
    })
}

/// `shutil.copyfile(source, target)`: the content only.
///
/// # Errors
///
/// The `OSError` with the name of the file that could not be opened, with both names if the
/// copy itself fails.
fn copy_content(from: &Path, source: &str, to: &Path, target: &str) -> Result<(), Error> {
    let mut input = open_regular(OpenOptions::new().read(true), from, source)?;
    let options = &mut OpenOptions::new();
    let mut output = open_regular(options.write(true).create(true).mode(0o600), to, target)?;
    output
        .set_len(0)
        .and_then(|()| std::io::copy(&mut input, &mut output))
        .map(|_| ())
        .map_err(|e| os_error2(&e, source, target))
}

/// `tempfile.TemporaryDirectory()`: a new folder of mode 0700, removed when dropped.
struct TemporaryFolder(PathBuf);

impl TemporaryFolder {
    /// A folder in the first folder for temporary files that is writable (`TMPDIR`, else the
    /// folders `tempfile` tries), `None` without one.
    fn new(cwd: &Path) -> Option<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let folders = [
            std::env::temp_dir(),
            PathBuf::from("/tmp"),
            PathBuf::from("/var/tmp"),
            PathBuf::from("/usr/tmp"),
            cwd.to_path_buf(),
        ];
        folders.iter().find_map(|folder| {
            (0..10).find_map(|attempt| {
                let path = folder.join(format!("eos-config-{}", random_name(attempt)));
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&path)
                    .ok()
                    .map(|()| Self(path))
            })
        })
    }
}

impl Drop for TemporaryFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Eight characters no other call gives.
fn random_name(attempt: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(attempt);
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())[..8].to_owned()
}

/// `tempfile.mkstemp(dir=parent, prefix=f".{name}.", suffix=".tmp")`: a new file of mode
/// 0600 with a name no other file has.
fn temporary_file(
    parent: &Path,
    name: &str,
) -> Result<(PathBuf, std::fs::File), (std::io::Error, Error)> {
    let mut attempt = 0;
    loop {
        let path = parent.join(format!(".{name}.{}.tmp", random_name(attempt)));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                attempt += 1;
            }
            Err(error) => {
                let shown = os_error(&error, &path.to_string_lossy());
                return Err((error, shown));
            }
        }
    }
}

/// `migrate_config_file(config_file, backup_file, overrides)`: whether the file is up to date or was
/// migrated. Only a successful migration replaces the file; the old file is copied to the
/// backup file right before. `overrides` are those of [`migrate_file_data`].
///
/// # Errors
///
/// What reading the file raises, other than a missing file and a `JSONDecodeError`
/// (which give `false`): `PermissionError`, `IsADirectoryError`, `UnicodeDecodeError`, the
/// `RecursionError` and the `ValueError` of a too long int of `json.load`.
pub fn migrate_config_file(
    classes: &Classes,
    files: &Files,
    config_file: &str,
    backup_file: &str,
    version: &str,
    overrides: &[&Dict],
) -> Result<bool, Error> {
    let config_data = match files.read_json(config_file) {
        Ok(data) => data,
        Err(Error::Raised(error))
            if error.class == "FileNotFoundError" || error.class == "JSONDecodeError" =>
        {
            eos_log::error!(
                "config.configmigrate",
                "Failed to read configuration file '{config_file}': {}",
                error.message
            );
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    if let Value::Dict(data) = &config_data
        && let Some(Value::Dict(general)) = data.get_str("general")
        && let Some(v) = general.get_str("version")
        && py_eq(v, &Value::from(version))
    {
        return Ok(true);
    }
    let migrated = match migrate_file_data(classes, &config_data, version, overrides) {
        Ok(migrated) => migrated,
        Err(error) => {
            eos_log::error!(
                "config.configmigrate",
                "Unexpected error during migration: {error}"
            );
            return Ok(false);
        }
    };
    let options = eos_coremodel::pyjson::DumpsOptions {
        indent: Some(eos_coremodel::pyjson::Indent::Width(4)),
        ensure_ascii: false,
        ..eos_coremodel::pyjson::DumpsOptions::default()
    };
    let json_str = match eos_coremodel::pyjson::dumps(&migrated, &options) {
        Ok(text) => text,
        Err(error) => {
            eos_log::error!(
                "config.configmigrate",
                "Unexpected error during migration: {}",
                error.message
            );
            return Ok(false);
        }
    };
    let backed_up = match files.back_up(config_file, backup_file) {
        Ok(name) => Some(files.on_disk(&name)),
        Err(error) => {
            eos_log::warning!(
                "config.configmigrate",
                "Failed to backup existing config ({error}). Continuing without backup."
            );
            None
        }
    };
    if let Err(error) = files.replace_config_file(config_file, &json_str, backed_up.as_deref()) {
        eos_log::error!(
            "config.configmigrate",
            "Failed to write migrated configuration to '{config_file}': {error}"
        );
        return Ok(false);
    }
    Ok(true)
}
