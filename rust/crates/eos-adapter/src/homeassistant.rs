//! `adapter/homeassistant.py:HomeAssistantAdapter`. Only the caller supplies
//! credentials and a transport. The integration does not read the environment.

use std::collections::{BTreeMap, BTreeSet};

use eos_config::config::ConfigEos;
use eos_coremodel::pydantic::getattr;
use eos_data::{
    measurement::Measurement,
    timestamp::{instant_us, now},
};
use eos_emplan::emplan::plan::get_active_instructions;
use eos_loadfeed::support::{Failure, check_body, field, http_error, list, request_logged};
use eos_optimization::solution::{Column, OptimizationSolution};
use eos_providersettings::adapter::homeassistant::HOMEASSISTANT_ENTITY_ID_PREFIX as PREFIX;
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Response, Seconds, Timeout, Transport};
use eos_time::{datetime::DateTime, pystr};

use crate::{Error, Result, adapterabc::mode};

/// Supervisor endpoint used inside a Home Assistant add-on.
pub const CORE_API: &str = "http://supervisor/core/api";

/// Entity API used by the adapter, the configuration and the PV provider.
pub struct HomeAssistant<'a> {
    transport: &'a dyn Transport,
    supervisor_token: Option<&'a str>,
}

impl<'a> HomeAssistant<'a> {
    /// Bind one set of requests to the caller's transport and optional token.
    pub fn new(transport: &'a dyn Transport, supervisor_token: Option<&'a str>) -> Self {
        Self {
            transport,
            supervisor_token,
        }
    }

    fn arguments(&self) -> Result<Arguments> {
        let token = self
            .supervisor_token
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::runtime("Missing SUPERVISOR_TOKEN environment variable."))?;
        Ok(Arguments {
            headers: Some(vec![
                ("Authorization".into(), Some(format!("Bearer {token}"))),
                ("Content-Type".into(), Some("application/json".into())),
            ]),
            timeout: Timeout::both(Seconds::Int(10)),
            ..Arguments::default()
        })
    }

    fn read(&self, entity: Option<&str>) -> Result<Response> {
        let mut url = format!("{CORE_API}/states");
        if let Some(id) = entity {
            url.push('/');
            url.push_str(id);
        }
        let response =
            eos_requests::get(self.transport, &url, &self.arguments()?).map_err(http_error)?;
        if !response.ok() {
            let name = entity.unwrap_or("entity states");
            return Err(Error::value(format!(
                "Failed to read {name}: {}",
                response.text().map_err(http_error)?
            )));
        }
        Ok(response)
    }

    /// List non-EOS entities in sorted order, including duplicates.
    pub fn get_homeassistant_entity_ids(&self) -> Result<Vec<String>> {
        // The entire installation's /states response can contain large, unrelated
        // attributes. Deserialize only entity_id, within the transport body limit.
        #[derive(serde::Deserialize)]
        struct Entity {
            entity_id: String,
        }
        let response = self.read(None)?;
        let states: Vec<Entity> = serde_json::from_slice(&response.content)
            .map_err(|e| Error::new("JSONDecodeError", e.to_string()))?;
        let mut ids: Vec<_> = states
            .into_iter()
            .map(|state| state.entity_id)
            .filter(|id| !id.starts_with(PREFIX))
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// Read the raw state, leaving free text unchanged.
    pub fn get_entity_state(&self, entity_id: &str) -> Result<String> {
        let response = self.read(Some(entity_id))?;
        check_body(&response.content)?;
        Ok(string_field(&response.json().map_err(http_error)?, "state")?.to_owned())
    }

    /// `PVForecastHomeAssistant._request_entity_state`, including attributes.
    /// An external base URL always uses its own token. The supervisor token
    /// stays on the supervisor path.
    pub fn pv_entity(
        &self,
        base_url: Option<&str>,
        token: Option<&str>,
        id: &str,
    ) -> Result<Value> {
        let (api, token) = match base_url.filter(|s| !s.is_empty()) {
            Some(url) => (format!("{}/api", url.trim_end_matches('/')), token),
            None => (CORE_API.to_owned(), self.supervisor_token),
        };
        let token = token.filter(|s| !s.is_empty()).ok_or_else(|| Error::runtime(
            "No Home Assistant access token available. Set 'pvforecast.homeassistant.token' (and 'base_url') when EOS is not running as a Home Assistant add-on."))?;
        let url = format!("{api}/states/{id}");
        let headers = [
            ("Authorization", &*format!("Bearer {token}")),
            ("Content-Type", "application/json"),
        ];
        let failure = Failure {
            module: "prediction.pvforecasthomeassistant",
            message: &format!("Failed to fetch pvforecast entity '{id}'"),
            error: &format!("Failed to fetch pvforecast entity '{id}' from Home Assistant"),
        };
        request_logged(self.transport, &url, &headers, 30, None, &failure)?
            .json()
            .map_err(http_error)
    }

    /// Write one entity. Only 200 and 201 count as successful updates.
    pub fn set_entity_state(
        &self,
        entity_id: &str,
        state: Value,
        attributes: Option<Dict>,
    ) -> Result<()> {
        let mut args = self.arguments()?;
        args.json = Some(Value::Dict(Dict::from_str_pairs(vec![
            ("state".into(), state),
            (
                "attributes".into(),
                Value::Dict(attributes.unwrap_or_default()),
            ),
        ])));
        let response = eos_requests::post(
            self.transport,
            &format!("{CORE_API}/states/{entity_id}"),
            &args,
        )
        .map_err(http_error)?;
        if !matches!(response.status_code, 200 | 201) {
            return Err(Error::value(format!(
                "Failed to update {entity_id}: {}",
                response.text().map_err(http_error)?
            )));
        }
        Ok(())
    }

    /// Missing and unavailable readings are skipped. Boolean states are valid
    /// configuration values but never numeric measurements.
    pub fn read_measurement_value(&self, entity_id: &str) -> Result<Option<f64>> {
        let state = self.get_entity_state(entity_id)?;
        if state.is_empty() {
            return Ok(None);
        }
        match convert_entity_state(&state) {
            Value::None => Ok(None),
            Value::Float(value) => Ok(Some(value)),
            _ => Err(Error::value(format!(
                "State '{state}' of entity '{entity_id}' is not a number."
            ))),
        }
    }
}

fn string_field<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    let Value::Dict(fields) = object else {
        return Err(Error::type_error("Expected an entity state object"));
    };
    fields
        .get_str(key)
        .ok_or_else(|| Error::key(key))?
        .as_str_like()
        .ok_or_else(|| Error::type_error(format!("Expected string field {key}")))
}

/// `_convert_entity_state` normalizes binary and numeric values only.
pub fn convert_entity_state(state: &str) -> Value {
    let value = pystr::lower(pystr::strip(state));
    match value.as_str() {
        "unavailable" | "unknown" | "none" => Value::None,
        "on" | "true" | "yes" | "y" | "open" | "opening" | "locked" | "home" | "detected"
        | "active" => Value::Bool(true),
        "off" | "false" | "no" | "n" | "closed" | "closing" | "unlocked" | "not_home" | "clear"
        | "idle" => Value::Bool(false),
        _ => pystr::float(&value).map_or_else(|_| Value::from(state), Value::Float),
    }
}

const METERS: [&str; 4] = ["load", "grid_export", "grid_import", "pv_production"];

// Configuration can arrive via REST. Bound the number of individual blocking
// requests and the depth of nested writes before copying mappings or starting I/O.
fn settings(config: &ConfigEos) -> Result<&Value> {
    let settings = field(field(config.instance(), "adapter"), "homeassistant");
    let Value::Model(model) = settings else {
        return Err(Error::value("Missing Home Assistant settings"));
    };
    let mut remaining = 1024_usize;
    for (_, value) in &model.dict {
        let count = match value {
            Value::List(items) => items.len(),
            Value::Dict(items) => items.len(),
            _ => continue,
        };
        remaining = remaining
            .checked_sub(count)
            .ok_or_else(|| Error::not_supported("Too many Home Assistant entity mappings"))?;
        if let Value::Dict(items) = value
            && items
                .iter()
                .any(|(key, _)| key.as_str_like().is_some_and(|s| s.split('/').count() > 64))
        {
            return Err(Error::not_supported(
                "Home Assistant setting path is too deep",
            ));
        }
    }
    Ok(settings)
}

#[derive(Default)]
pub(crate) struct State {
    pub meter_keys_changed: bool,
    legacy_warning: bool,
    pub diagnostics: Vec<String>,
    pub failures: Vec<usize>,
}

fn mapping(settings: &Value, key: &str) -> Vec<(String, String)> {
    let Value::Dict(items) = field(settings, key) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|(k, v)| Some((k.as_str_like()?.to_owned(), v.as_str_like()?.to_owned())))
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    list(value)
        .iter()
        .filter_map(Value::as_str_like)
        .map(str::to_owned)
        .collect()
}

fn sync_setting(
    client: &HomeAssistant<'_>,
    config: &mut ConfigEos,
    key: &str,
    id: &str,
) -> Result<()> {
    let value = convert_entity_state(&client.get_entity_state(id)?);
    if matches!(value, Value::None) {
        return Ok(());
    }
    config.get_nested_value(key).map_err(|error| {
        let error = Error::from_model(error);
        match error.class.as_str() {
            "AttributeError" | "IndexError" | "KeyError" => Error::value(format!(
                "Config key '{key}' of entity '{id}' is not an existing setting: {error}"
            )),
            _ => error,
        }
    })?;
    config
        .set_nested_value(key, &value)
        .map_err(Error::from_model)
}

// Refresh the channel descriptions and configured keys without replacing the live
// sequence (its records, store, pending writes and time zone belong to the worker).
fn refresh_channels(config: &ConfigEos, measurement: &mut Measurement) -> Result<()> {
    let common = measurement.sequence.settings.clone();
    eos_config::measurement::refresh(config, measurement, common)
}

#[derive(Default)]
struct Registered<'a> {
    exact: BTreeSet<&'a str>,
    aliases: BTreeMap<String, Option<&'a str>>,
}

impl<'a> Registered<'a> {
    fn new(keys: &'a [String]) -> Self {
        let mut registered = Self::default();
        for key in keys {
            if registered.exact.insert(key) {
                registered
                    .aliases
                    .entry(key.replace('-', "_"))
                    .and_modify(|candidate| *candidate = None)
                    .or_insert(Some(key));
            }
        }
        registered
    }

    fn resolve(&self, key: &'a str, state: &mut State) -> &'a str {
        if self.exact.contains(key) {
            return key;
        }
        match self.aliases.get(key) {
            Some(Some(name)) => {
                if !state.legacy_warning {
                    state.note(format!(
                        "Legacy device measurement key '{key}' mapped to registered key '{name}'."
                    ));
                    state.legacy_warning = true;
                }
                name
            }
            Some(None) => {
                state.note(format!(
                    "Ambiguous legacy device measurement key '{key}'; leaving it unchanged."
                ));
                key
            }
            None => key,
        }
    }
}

impl State {
    // Limit retained log text even when every entity returns a large error body.
    fn note(&mut self, message: String) {
        if self.diagnostics.len() < 256 {
            self.diagnostics.push(message.chars().take(4096).collect());
        }
    }

    fn record(&mut self, outcome: Result<()>) {
        if let Err(error) = outcome {
            let index = self.diagnostics.len();
            self.note(error.to_string());
            if self.diagnostics.len() > index {
                self.failures.push(index);
            }
        }
    }

    fn measure(
        &mut self,
        client: &HomeAssistant<'_>,
        measurement: &mut Measurement,
        date: &DateTime,
        key: &str,
        id: &str,
    ) {
        self.record(client.read_measurement_value(id).and_then(|reading| {
            if let Some(value) = reading {
                measurement
                    .sequence
                    .update_value(date, vec![(key.to_owned(), Value::Float(value))])?;
            }
            Ok(())
        }));
    }

    pub(crate) fn acquire(
        &mut self,
        client: &HomeAssistant<'_>,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        start: &DateTime,
        observation: &DateTime,
    ) -> Result<()> {
        let sync = mapping(settings(config)?, "config_entity_ids");
        for (key, id) in &sync {
            self.record(sync_setting(client, config, key, id));
        }

        // A mapping may itself have changed subsequent settings.
        let settings = settings(config)?;
        let devices = mapping(settings, "device_measurement_entity_ids");
        let meters = METERS.map(|group| {
            (
                group,
                strings(field(settings, &format!("{group}_emr_entity_ids"))),
            )
        });
        let keys = strings(
            &config
                .get_nested_value("devices/measurement_keys")
                .map_err(Error::from_model)?,
        );
        refresh_channels(config, measurement)?;
        let registered = Registered::new(&keys);
        for (key, id) in devices {
            let resolved = registered.resolve(&key, self);
            if !id.is_empty() {
                self.measure(client, measurement, observation, resolved, &id);
            }
        }

        for (group, ids) in meters {
            if ids.is_empty() {
                continue;
            }
            let name = format!("{group}_emr_keys");
            let mut configured = strings(
                &config
                    .get_nested_value(&format!("measurement/{name}"))
                    .map_err(Error::from_model)?,
            );
            for id in ids {
                if !configured.contains(&id) {
                    configured.push(id.clone());
                    let value = Value::List(configured.iter().cloned().map(Value::from).collect());
                    config
                        .assign("measurement", &name, value)
                        .map_err(Error::from_model)?;
                    self.meter_keys_changed = true;
                    refresh_channels(config, measurement)?;
                }
                self.measure(client, measurement, start, &id, &id);
            }
        }
        Ok(())
    }

    pub(crate) fn dispatch(
        &mut self,
        client: &HomeAssistant<'_>,
        config: &ConfigEos,
        plan: &Value,
        solution: Option<&OptimizationSolution>,
    ) -> Result<()> {
        let settings = settings(config)?;
        let entities = strings(field(settings, "solution_entity_ids"));
        if !entities.is_empty()
            && let Some(solution) = solution
            && let Some(row) = current_row(solution)?
        {
            for id in entities {
                let key = id.strip_prefix(PREFIX).unwrap_or(&id);
                self.record(
                    solution_value(solution, row, key)
                        .and_then(|value| client.set_entity_state(&id, value, None)),
                );
            }
        }

        let instructions = get_active_instructions(plan, None).map_err(Error::from_core)?;
        let ids: BTreeSet<_> = strings(field(settings, "device_instruction_entity_ids"))
            .into_iter()
            .collect();
        for instruction in &instructions {
            let Some(mode) = mode(instruction) else {
                continue;
            };
            let Value::Model(model) = instruction else {
                continue;
            };
            let resource = getattr(model, "resource_id")
                .map_err(Error::from_core)?
                .str();
            let id = format!("{PREFIX}{resource}");
            if ids.contains(&id) {
                let mut attributes = Dict::new();
                attributes.insert("operation_mode_factor".into(), mode.factor.clone());
                if let Some(threshold) = mode.threshold {
                    attributes.insert("peak_shaving_threshold_w".into(), threshold.clone());
                }
                self.record(client.set_entity_state(
                    &id,
                    pystr::lower(mode.id).into(),
                    Some(attributes),
                ));
            }
        }
        Ok(())
    }
}

fn current_row(solution: &OptimizationSolution) -> Result<Option<usize>> {
    let at = instant_us(&now()?)?;
    if let Some(end) = &solution.valid_until
        && at >= instant_us(end)?
    {
        return Ok(None);
    }
    for (row, start) in solution.solution.index.iter().enumerate().rev() {
        if instant_us(start)? <= at {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn solution_value(solution: &OptimizationSolution, row: usize, key: &str) -> Result<Value> {
    // date_time is a pandas Timestamp and requests.json cannot encode it.
    if key == "date_time" {
        return Err(Error::type_error(
            "Object of type Timestamp is not JSON serializable",
        ));
    }
    match solution.solution.column(key) {
        Some(Column::Floats(values)) => values.get(row).copied().map(Value::Float),
        Some(Column::Optional(values)) => {
            values.get(row).map(|v| v.map_or(Value::None, Value::Float))
        }
        None => None,
    }
    .ok_or_else(|| Error::key(key))
}

#[cfg(test)]
mod tests {
    use super::{Registered, State};

    #[test]
    fn exact_keys_win_and_ambiguous_aliases_are_never_guessed() {
        let keys = ["bat-1-soc", "bat_1-soc", "other_key", "other-key"].map(String::from);
        let registered = Registered::new(&keys);
        let mut state = State::default();
        for key in ["bat-1-soc", "other_key", "custom"] {
            assert_eq!(registered.resolve(key, &mut state), key);
        }
        assert!(state.diagnostics.is_empty());
        assert_eq!(registered.resolve("bat_1_soc", &mut state), "bat_1_soc");
        assert!(state.diagnostics[0].contains("Ambiguous"));
    }
}
