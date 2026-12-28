//! `_config_snapshot`: the settings of a report without what names the installation.

use eos_config::config::ConfigEos;
use eos_coremodel::pyjson;
use eos_pydantic::{
    serialize::{DumpOptions, model_dump_json_mode},
    value::{Dict, Value},
};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

use crate::{Redact, failed};

/// `_CONFIG_SNAPSHOT_EXCLUDE`, and `eosdash.home`, which only Wattwerk has: the names of
/// rooms and vehicles. The other settings of Wattwerk alone (`prediction`: price lookback
/// and history, fallback and age of the weather) say nothing about the installation.
const PRIVATE: &str = include_str!("private.json");

/// Settings with an absolute time, by group of devices.
const TIMES: [(&str, [&str; 2]); 3] = [
    (
        "batteries",
        ["min_soc_deadline_datetime", "charge_start_datetime"],
    ),
    (
        "electric_vehicles",
        ["min_soc_deadline_datetime", "charge_start_datetime"],
    ),
    (
        "home_appliances",
        ["earliest_start_datetime", "deadline_datetime"],
    ),
];

fn entry<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    match value {
        Value::Dict(dict) => dict.get_mut(&Value::from(key)),
        _ => None,
    }
}

/// The settings as a report holds them: no computed values, no location, address, account or
/// name, the times of devices in UTC, secrets masked.
///
/// # Errors
/// Settings that cannot be dumped or masked.
pub fn config_snapshot(config: &ConfigEos, redact: Redact<'_>) -> std::io::Result<Value> {
    let options = DumpOptions {
        exclude: Some(pyjson::loads(PRIVATE).map_err(failed)?),
        exclude_computed_fields: true,
        ..DumpOptions::default()
    };
    let mut settings = config
        .scoped(|| model_dump_json_mode(config.instance(), &options))
        .map_err(failed)?;
    if let Some(devices) = entry(&mut settings, "devices") {
        for (group, fields) in TIMES {
            let Some(Value::Dict(group)) = entry(devices, group) else {
                continue;
            };
            for n in 0..group.len() {
                let Some((_, device)) = group.get_index_mut(n) else {
                    break;
                };
                for field in fields {
                    if let Some(value) = entry(device, field)
                        && let Value::Str(text) = value
                    {
                        *value = Value::Str(utc(text)?);
                    }
                }
            }
        }
    }
    redact(&settings).ok_or_else(|| failed("the settings cannot be masked"))
}

/// `to_datetime(value, in_timezone="UTC", as_string=True)`, which hides the offset of the
/// installation.
fn utc(text: &str) -> std::io::Result<String> {
    let answer = to_datetime(
        &Input::Str(text.to_owned()),
        &Input::Bool(true),
        &Input::Str("UTC".to_owned()),
        false,
        false,
    )
    .map_err(failed)?;
    match answer {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(failed("not a text")),
    }
}

/// A dict of text keys.
pub(crate) fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}
