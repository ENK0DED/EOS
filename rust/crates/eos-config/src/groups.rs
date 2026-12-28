//! The bookkeeping of `config/config.py` on plain settings: the groups (e.g. of devices)
//! that a value set at runtime replaces as a whole, the former import limit of replaced
//! inverters, and what a backup overrides of the configuration file.

use std::collections::BTreeSet;

use eos_coremodel::pydantic::DumpArgs;
use eos_devsettings::formersettings::{FORMER_IMPORT_LIMIT, move_former_import_limit};
use eos_pydantic::serialize::DumpOptions;
use eos_pydantic::value::{Dict, ModelInstance, Value, try_py_eq};
use eos_settings::eosconfig::{former_section, loaded_source};

use crate::base::attr;
use crate::config::{merge_runtime_settings, settings_model_of};
use crate::error::{Error, class_of, from_core, from_former, from_settings, is_value_error};

/// `SettingPath`: the path of a setting, e.g. `["devices", "batteries"]`.
pub type SettingPath = Vec<String>;

/// The paths of groups.
pub type Groups = BTreeSet<SettingPath>;

/// `_INVERTERS`.
#[must_use]
pub fn inverters() -> SettingPath {
    vec!["devices".into(), "inverters".into()]
}

/// `_IMPORT_LIMIT`.
#[must_use]
pub fn import_limit() -> SettingPath {
    vec![
        "devices".into(),
        "grid_connection".into(),
        "import_limit_w".into(),
    ]
}

/// `_replaced_groups(value, path)`: the paths of the groups that a value set at a path
/// replaces as a whole. A group is a dict, `None` clears one. A field of a model that was
/// not sent is not replaced, it falls back to the lower settings sources.
#[must_use]
pub fn replaced_groups(value: &Value, path: &[String]) -> Groups {
    let mut groups = Groups::new();
    let mut stack = vec![(value, path.to_vec())];
    while let Some((value, path)) = stack.pop() {
        if matches!(value, Value::None | Value::Dict(_)) {
            groups.insert(path);
        } else if let Some(model) = settings_model_of(value) {
            for field in &model.fields_set {
                if let Some(member) = model.get(field)
                    && !matches!(member, Value::None)
                {
                    let mut path = path.clone();
                    path.push(field.clone());
                    stack.push((member, path));
                }
            }
        }
    }
    groups
}

/// `_without_groups(settings, groups)`: the settings of a source without the groups. A dict
/// that gets empty is left out as well: `to_config_json` would take it for a value of the
/// source, and not save what was set at runtime instead.
#[must_use]
pub fn without_groups(settings: &Dict, groups: &Groups) -> Dict {
    if groups.is_empty() {
        return settings.clone();
    }
    let mut remaining = Dict::new();
    for (key, value) in settings.iter() {
        let below: Groups = groups
            .iter()
            .filter(|path| path.first().map(String::as_str) == key.as_str_like())
            .map(|path| path[1..].to_vec())
            .collect();
        if below.contains(&Vec::new()) {
            continue;
        }
        let member = match value {
            // As deep as the paths of the groups, not as the settings.
            Value::Dict(inner) if !below.is_empty() => {
                let member = without_groups(inner, &below);
                if member.is_empty() && !inner.is_empty() {
                    continue;
                }
                Value::Dict(member)
            }
            other => other.clone(),
        };
        remaining.insert(key.clone(), member);
    }
    remaining
}

/// `_has_import_limit(settings)`: whether settings to apply hold an import limit of the grid
/// connection.
#[must_use]
pub fn has_import_limit(settings: &Value) -> bool {
    let mut settings = settings;
    for key in import_limit() {
        match attr(settings, &key) {
            Some(member) => settings = member,
            None => return false,
        }
    }
    !matches!(settings, Value::None)
}

/// `_former_import_limit(sources)`: the lowest import limit of the grid connection with all
/// inverters of the sources (in priority sequence), `None` if no inverter has one.
///
/// # Errors
///
/// The `ValueError` of a former limit that is no number above 0.
pub fn former_import_limit(sources: &[Dict]) -> Result<Option<Value>, Error> {
    let mut inverters = Dict::new();
    let mut grid = Dict::new();
    for source in sources.iter().rev() {
        let Some(Value::Dict(devices)) = source.get_str("devices") else {
            continue;
        };
        if let Some(Value::Dict(members)) = devices.get_str("inverters") {
            for (key, inverter) in members.iter() {
                if let Value::Dict(inverter) = inverter
                    && let Some(limit) = inverter.get_str(FORMER_IMPORT_LIMIT)
                {
                    let limit =
                        Dict::from_str_pairs(vec![(FORMER_IMPORT_LIMIT.to_owned(), limit.clone())]);
                    inverters.insert(key.clone(), Value::Dict(limit));
                }
            }
        }
        let connection = match devices.get_str("grid_connection") {
            Some(Value::Dict(connection)) => connection.clone(),
            Some(connection @ Value::Model(_)) => {
                let args = DumpArgs {
                    options: DumpOptions {
                        exclude_unset: true,
                        ..DumpOptions::default()
                    },
                    ..DumpArgs::default()
                };
                match eos_coremodel::pydantic::model_dump(connection, &args)
                    .map_err(|e| from_core(&e))?
                {
                    Value::Dict(connection) => connection,
                    _ => Dict::new(),
                }
            }
            _ => Dict::new(),
        };
        for (key, value) in connection.into_pairs() {
            grid.insert(key, value);
        }
    }
    if inverters.is_empty() {
        return Ok(None);
    }
    let devices = Dict::from_str_pairs(vec![
        ("inverters".into(), Value::Dict(inverters)),
        ("grid_connection".into(), Value::Dict(grid)),
    ]);
    let moved = move_former_import_limit(&devices)
        .map_err(from_former)?
        .unwrap_or(devices);
    Ok(moved
        .get_str("grid_connection")
        .and_then(|grid| attr(grid, "import_limit_w"))
        .filter(|limit| !matches!(limit, Value::None))
        .cloned())
}

/// `_without_overridden(settings, higher)`: the settings of a source without those that
/// another source overrides.
#[must_use]
pub fn without_overridden(settings: &Dict, higher: &Dict) -> Dict {
    let mut remaining = Dict::new();
    for (key, value) in settings.iter() {
        match (value, higher.get(key)) {
            (value, None) => remaining.insert(key.clone(), value.clone()),
            (Value::Dict(value), Some(Value::Dict(higher))) => {
                let member = without_overridden(value, higher);
                if !member.is_empty() {
                    remaining.insert(key.clone(), Value::Dict(member));
                }
            }
            _ => {}
        }
    }
    remaining
}

/// `_add_named_values(settings, model, named)`: the values of a model added to settings
/// where other settings name a value, those the settings hold already are kept. Settings
/// without default values do not override a source that holds another value; with the
/// default values added they do. Returns the paths of the groups that were named.
///
/// # Errors
///
/// The errors of the dump of a value.
pub fn add_named_values(
    settings: &mut Dict,
    model: &ModelInstance,
    named: &Dict,
    path: &[String],
) -> Result<Groups, Error> {
    let mut groups = Groups::new();
    let mut dumped = None;
    for (key, other) in named.iter() {
        let Some(name) = key.as_str_like() else {
            continue;
        };
        let Some(field) = model.class.field(name) else {
            continue;
        };
        if field.field.exclude {
            continue;
        }
        let Some(value) = model.get(name) else {
            continue;
        };
        let mut at = path.to_vec();
        at.push(name.to_owned());
        if let (Some(value), Value::Dict(other)) = (settings_model_of(value), other) {
            // As deep as the models, not as the settings.
            let mut member = match settings.get(key) {
                Some(Value::Dict(member)) => member.clone(),
                _ => Dict::new(),
            };
            groups.extend(add_named_values(&mut member, value, other, &at)?);
            if member.is_empty() {
                settings.remove(key);
            } else {
                settings.insert(key.clone(), Value::Dict(member));
            }
            continue;
        }
        if matches!(value, Value::Dict(_))
            || (matches!(value, Value::None) && matches!(other, Value::Dict(_)))
        {
            groups.insert(at);
        }
        if settings.get(key).is_some() {
            continue;
        }
        if dumped.is_none() {
            let options = DumpOptions {
                exclude_computed_fields: true,
                ..DumpOptions::default()
            };
            let model = Value::Model(Box::new(model.clone()));
            dumped = Some(
                eos_pydantic::serialize::model_dump(&model, &options)
                    .map_err(|e| crate::error::raised(e.class, e.message))?,
            );
        }
        // A setting of Wattwerk is left out of dumps while it has its default value.
        let value = dumped
            .as_ref()
            .and_then(|dumped| attr(dumped, name))
            .unwrap_or(value);
        settings.insert(key.clone(), value.clone());
    }
    Ok(groups)
}

/// `merged(sources, section)` of `_file_planning`: the planning settings of the sources,
/// with the fields of a former section moved.
fn merged_planning(sources: &[&Dict], section: &str) -> Result<Dict, Error> {
    let mut result = Value::Dict(Dict::new());
    for settings in sources.iter().rev() {
        let settings = loaded_source(settings, section)
            .map_err(from_settings)?
            .into_inner();
        if let Some(optimization @ Value::Dict(_)) = settings.get_str("optimization") {
            result = merge_runtime_settings(&result, optimization)?;
        }
    }
    Ok(match result {
        Value::Dict(result) => result,
        _ => Dict::new(),
    })
}

/// `effective(sources)` of `_file_planning`: the planning settings of the sources in the
/// form of this version.
fn effective_planning(sources: &[&Dict]) -> Result<Dict, Error> {
    use eos_commonsettings::optimization::normalize_optimization_settings;
    let names: Vec<Dict> = sources.iter().map(|&source| source.clone()).collect();
    let normalized = merged_planning(sources, former_section(&names)).and_then(|planning| {
        // The section can differ from the one of the last setup.
        normalize_optimization_settings(&Value::Dict(planning), true)
    });
    let normalized = match normalized {
        Ok(planning) => planning,
        Err(error) if is_value_error(&error) || class_of(&error) == "TypeError" => {
            // Without the file another former section can count. The next setup checks it.
            eos_commonsettings::runtime::log(
                "DEBUG",
                &format!("Former planning settings can not be converted: {error}"),
            );
            let mut planning = merged_planning(sources, "")?;
            for section in ["genetic", "genetic0"] {
                planning.remove(&Value::from(section));
            }
            if planning.get_str("algorithm").is_none() {
                planning.insert(Value::from("algorithm"), Value::from("GENETIC"));
            }
            normalize_optimization_settings(&Value::Dict(planning), true)?
        }
        Err(error) => return Err(error),
    };
    Ok(match normalized {
        Value::Dict(planning) => planning,
        _ => Dict::new(),
    })
}

/// `added(values, others)` of `_file_planning`: what differs from the others.
fn added(values: &Dict, others: &Dict) -> Result<Dict, Error> {
    let mut result = Dict::new();
    for (key, value) in values.iter() {
        match (value, others.get(key)) {
            (Value::Dict(value), Some(Value::Dict(other))) => {
                let member = added(value, other)?;
                if !member.is_empty() {
                    result.insert(key.clone(), Value::Dict(member));
                }
            }
            (value, Some(other)) if try_py_eq(value, other).map_err(Error::Raised)? => {}
            (value, _) => result.insert(key.clone(), value.clone()),
        }
    }
    Ok(result)
}

/// `_file_planning(file, higher)`: the planning settings that only apply because of the
/// configuration file. Former fields also imply values, and which source counts is only
/// known for the merged settings, so the sources are compared with and without the file.
/// `higher` override the file, the highest priority first.
///
/// # Errors
///
/// The errors of planning settings that can not be normalized.
pub fn file_planning(file: &Dict, higher: &[&Dict]) -> Result<Dict, Error> {
    let mut with_file = higher.to_vec();
    with_file.push(file);
    added(
        &effective_planning(&with_file)?,
        &effective_planning(higher)?,
    )
}
