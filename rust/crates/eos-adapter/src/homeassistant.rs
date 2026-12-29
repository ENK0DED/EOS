//! `adapter/homeassistant.py:HomeAssistantAdapter`. Only the caller supplies
//! credentials and a transport. The integration does not read the environment.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use eos_config::config::ConfigEos;
use eos_data::foreign::{kind, plain};
use eos_data::measurement::Measurement;
use eos_loadfeed::support::{Failure, check_body, field, http_error, list, request_logged};
use eos_optimization::solution::OptimizationSolution;
use eos_providersettings::adapter::homeassistant::HOMEASSISTANT_ENTITY_ID_PREFIX as PREFIX;
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Class, Response, Seconds, Timeout, Transport};
use eos_time::{datetime::DateTime, pystr};

use crate::access::homeassistant_api;
use crate::adapterabc::Progress;
use crate::diagnostics::{Diagnostics, Kind};
use crate::dispatch::{active_instruction_states, active_solution_values};
use crate::{Error, Result};

/// The class of the error for a Home Assistant that cannot be reached: the remaining
/// requests of a stage are not sent.
pub(crate) const UNREACHABLE: &str = "HomeAssistantUnreachable";

/// `ENTITY_IDS_TTL_S`: the time the list of entity identifiers is reused.
const ENTITY_IDS_TTL: Duration = Duration::from_secs(60);

/// `ENTITY_IDS_FAILURE_TTL_S`: the time a failed request for them is not repeated.
const ENTITY_IDS_FAILURE_TTL: Duration = Duration::from_secs(30);

/// `convert_to_expected_unit`: a reading in the unit EOS stores (`W`, `kWh`, `degC` or
/// `factor`). Without a unit the reading is taken to be in it already.
///
/// # Errors
///
/// `ValueError` for a unit that cannot be converted.
pub fn convert_to_expected_unit(value: f64, unit: Option<&str>, expected: &str) -> Result<f64> {
    let Some(unit) = unit.filter(|unit| !unit.is_empty()) else {
        return Ok(value);
    };
    Ok(match (expected, unit) {
        ("degC", "°C") => value,
        ("degC", "°F") => (value - 32.0) * 5.0 / 9.0,
        ("degC", "K") => value - 273.15,
        ("W", "W") | ("kWh", "kWh") | ("factor", "factor") => value * 1.0,
        ("W", "kW") | ("kWh", "MWh") => value * 1000.0,
        ("W", "MW") => value * 1_000_000.0,
        ("kWh", "Wh") => value * 0.001,
        ("factor", "%") => value * 0.01,
        _ => {
            // A unit is short: anything else is no unit, and is not quoted.
            let unit = if unit.chars().count() <= 12 {
                format!("'{unit}'")
            } else {
                format!("({})", kind(&unit.into()))
            };
            return Err(Error::value(format!(
                "Unit {unit} cannot be converted to '{expected}'."
            )));
        }
    })
}

/// `_expected_unit`: the unit EOS stores under a device measurement key, if it is defined.
pub fn expected_unit(measurement_key: &str) -> Option<&'static str> {
    [("-soc-factor", "factor"), ("-degc", "degC"), ("-w", "W")]
        .into_iter()
        .find_map(|(suffix, unit)| measurement_key.ends_with(suffix).then_some(unit))
}

/// `_cannot_connect`: no connection could be established (refused, unknown host, connect
/// timeout), unlike one that broke during the request. The error keeps the cause requests
/// wraps as the text urllib3 writes for it.
fn cannot_connect(error: &eos_requests::Error) -> bool {
    match error.class() {
        Class::ConnectTimeout => true,
        Class::ConnectionError => [
            "(Caused by NewConnectionError(",
            "(Caused by NameResolutionError(",
        ]
        .iter()
        .any(|cause| error.message().contains(cause)),
        _ => false,
    }
}

/// The error of a request, with the class [`UNREACHABLE`] where no other one can succeed.
fn request_error(error: eos_requests::Error) -> Error {
    if cannot_connect(&error) {
        Error::new(
            UNREACHABLE,
            format!("Home Assistant is not reachable: {}", error.told()),
        )
    } else {
        http_error(error)
    }
}

/// Entity API used by the adapter, the configuration and the PV provider.
pub struct HomeAssistant<'a> {
    transport: &'a dyn Transport,
    supervisor_token: Option<&'a str>,
    base_url: Option<String>,
    token: Option<String>,
}

impl<'a> HomeAssistant<'a> {
    /// Bind one set of requests to the caller's transport and optional token of the
    /// Supervisor.
    pub fn new(transport: &'a dyn Transport, supervisor_token: Option<&'a str>) -> Self {
        Self {
            transport,
            supervisor_token,
            base_url: None,
            token: None,
        }
    }

    /// Use `base_url` and `token` of the settings (`_api_base_and_headers`): with a base URL
    /// the requests go to it with this token, else to the Supervisor with its own.
    #[must_use]
    pub fn with_access(mut self, base_url: Option<&str>, token: Option<&str>) -> Self {
        (self.base_url, self.token) = (base_url.map(str::to_owned), token.map(str::to_owned));
        self
    }

    /// Use the base URL and the token `config` has now.
    #[must_use]
    pub(crate) fn configured_by(mut self, config: &ConfigEos) -> Self {
        (self.base_url, self.token) = access(config);
        self
    }

    fn arguments(&self) -> Result<(String, Arguments)> {
        let (api, token) = homeassistant_api(
            self.base_url.as_deref(),
            self.token.as_deref(),
            self.supervisor_token,
            "adapter.homeassistant",
        )?;
        let args = Arguments {
            headers: Some(vec![
                ("Authorization".into(), Some(format!("Bearer {token}"))),
                ("Content-Type".into(), Some("application/json".into())),
            ]),
            timeout: Timeout::both(Seconds::Int(10)),
            ..Arguments::default()
        };
        Ok((api, args))
    }

    /// The plain words of an answer that is an error, without the tokens. Of an answer of
    /// Home Assistant itself (`{"message": ...}`) only this sentence is told.
    fn explanation(&self, response: &Response) -> Result<String> {
        let tokens: Vec<_> = self
            .token
            .as_deref()
            .into_iter()
            .chain(self.supervisor_token)
            .collect();
        let answer = check_body(&response.content)
            .ok()
            .and_then(|()| response.json().ok());
        if let Some(message) = answer
            .as_ref()
            .and_then(|a| string_field(a, "message").ok())
        {
            return Ok(plain(message, &tokens));
        }
        Ok(plain(&response.text().map_err(http_error)?, &tokens))
    }

    fn read(&self, entity: Option<&str>) -> Result<Response> {
        let (api, args) = self.arguments()?;
        let mut url = format!("{api}/states");
        if let Some(id) = entity {
            url.push('/');
            url.push_str(id);
        }
        let response = eos_requests::get(self.transport, &url, &args).map_err(request_error)?;
        if !response.ok() {
            let name = entity.unwrap_or("entity states");
            let message = format!("Failed to read {name}: {}", self.explanation(&response)?);
            // The caller notes the error of one entity, but only drops that of the list.
            if entity.is_none() {
                eos_log::error!("adapter.homeassistant", "{message}");
            }
            return Err(Error::value(message));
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
        let states: Vec<Entity> = serde_json::from_slice(&response.content).map_err(|e| {
            Error::new(
                "JSONDecodeError",
                format!(
                    "No list of entities: line {} column {}",
                    e.line(),
                    e.column()
                ),
            )
        })?;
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
        Ok(self.get_entity_state_and_unit(entity_id)?.0)
    }

    /// Read the state and the unit of measurement from one answer, so that both belong
    /// together. The unit is `None` if the entity has none.
    pub fn get_entity_state_and_unit(&self, entity_id: &str) -> Result<(String, Option<String>)> {
        let response = self.read(Some(entity_id))?;
        check_body(&response.content)?;
        let data = response.json().map_err(http_error)?;
        let state = string_field(&data, "state")?.to_owned();
        let unit = field(field(&data, "attributes"), "unit_of_measurement");
        Ok((state, unit.as_str_like().map(str::to_owned)))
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
        let (api, token) = homeassistant_api(
            base_url,
            token,
            self.supervisor_token,
            "pvforecast.homeassistant",
        )?;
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
        let (api, mut args) = self.arguments()?;
        args.json = Some(Value::Dict(Dict::from_str_pairs(vec![
            ("state".into(), state),
            (
                "attributes".into(),
                Value::Dict(attributes.unwrap_or_default()),
            ),
        ])));
        let response =
            eos_requests::post(self.transport, &format!("{api}/states/{entity_id}"), &args)
                .map_err(request_error)?;
        if !matches!(response.status_code, 200 | 201) {
            return Err(Error::value(format!(
                "Failed to update {entity_id}: {}",
                self.explanation(&response)?
            )));
        }
        Ok(())
    }

    /// `_read_measurement_value`: missing and unavailable readings are skipped. Boolean
    /// states are valid configuration values but never numeric measurements. The reading is
    /// converted from the unit of the entity to `expected_unit`, if there is one.
    pub fn read_measurement_value(
        &self,
        entity_id: &str,
        expected_unit: Option<&str>,
    ) -> Result<Option<f64>> {
        let (state, unit) = self.get_entity_state_and_unit(entity_id)?;
        if state.is_empty() {
            return Ok(None);
        }
        let value = match convert_entity_state(&state) {
            Value::None => return Ok(None),
            Value::Float(value) => value,
            _ => {
                return Err(Error::value(format!(
                    "State of entity '{entity_id}' is not a number ({}).",
                    kind(&state.into())
                )));
            }
        };
        let Some(expected) = expected_unit else {
            return Ok(Some(value));
        };
        convert_to_expected_unit(value, unit.as_deref(), expected)
            .map(Some)
            .map_err(|error| Error::value(format!("Entity '{entity_id}': {error}")))
    }
}

/// `cached_homeassistant_entity_ids`: the entity identifiers of the last request with the
/// moment they expire. The configuration lists them on every read.
#[derive(Default)]
pub(crate) struct EntityIds(Mutex<Option<(Instant, Vec<String>)>>);

impl EntityIds {
    /// The kept list, or the answer of `request`; a failed one gives an empty list. The
    /// time counts from the end of the request, which may have waited for its timeout.
    pub fn get(
        &self,
        clock: impl Fn() -> Instant,
        request: impl FnOnce() -> Result<Vec<String>>,
    ) -> Vec<String> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((expires, ids)) = &*kept
            && clock() < *expires
        {
            return ids.clone();
        }
        let (ids, time) = match request() {
            Ok(ids) => (ids, ENTITY_IDS_TTL),
            Err(_) => (Vec::new(), ENTITY_IDS_FAILURE_TTL),
        };
        *kept = Some((clock() + time, ids.clone()));
        ids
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

/// The state of `HomeAssistantAdapter` across the stages.
#[derive(Default)]
pub(crate) struct State {
    pub meter_keys_changed: bool,
    legacy_warning: bool,
    /// Solution keys a solution contained since the start, or that were warned about.
    known_solution_keys: BTreeSet<String>,
}

/// The base URL and the token of the adapter settings.
pub(crate) fn access(config: &ConfigEos) -> (Option<String>, Option<String>) {
    let settings = field(field(config.instance(), "adapter"), "homeassistant");
    let text = |name| field(settings, name).as_str_like().map(str::to_owned);
    (text("base_url"), text("token"))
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
                "Config key '{key}' of entity '{id}' is not an existing setting: {}",
                error.message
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

    fn resolve(&self, key: &'a str, state: &mut State, notes: &mut Diagnostics) -> &'a str {
        if self.exact.contains(key) {
            return key;
        }
        match self.aliases.get(key) {
            Some(Some(name)) => {
                if !state.legacy_warning {
                    notes.add(
                        Kind::MeasurementKey,
                        &format!(
                            "Legacy device measurement key '{key}' mapped to registered key \
                             '{name}'."
                        ),
                    );
                    state.legacy_warning = true;
                }
                name
            }
            Some(None) => {
                notes.add(
                    Kind::MeasurementKey,
                    &format!(
                        "Ambiguous legacy device measurement key '{key}'; leaving it unchanged."
                    ),
                );
                key
            }
            None => key,
        }
    }
}

/// Note the error of one entity and go on with the next one, unless Home Assistant cannot
/// be reached: that ends the stage.
fn record(notes: &mut Diagnostics, outcome: Result<()>) -> Result<()> {
    match outcome {
        Err(error) if error.class == UNREACHABLE => Err(error),
        Err(error) => {
            notes.add(Kind::Entity, &error.to_string());
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// Read one entity and store it under a measurement key.
fn measure(
    client: &HomeAssistant<'_>,
    measurement: &mut Measurement,
    date: &DateTime,
    key: &str,
    id: &str,
    unit: Option<&str>,
) -> Result<()> {
    if let Some(value) = client.read_measurement_value(id, unit)? {
        measurement
            .sequence
            .update_value(date, vec![(key.to_owned(), Value::Float(value))])?;
    }
    Ok(())
}

/// `_meter_groups`: the configured meters with the name of their measurement key list.
fn meter_groups(settings: &Value) -> [(Vec<String>, String); 4] {
    METERS.map(|group| {
        (
            strings(field(settings, &format!("{group}_emr_entity_ids"))),
            format!("{group}_emr_keys"),
        )
    })
}

impl State {
    /// `_register_meter_keys`: each meter is a measurement key, registered before Home
    /// Assistant is asked, because the predictions use the readings of former runs also
    /// while it is not reachable.
    fn register_meters(&mut self, config: &mut ConfigEos, notes: &mut Diagnostics) -> Result<()> {
        for (ids, keys_name) in meter_groups(settings(config)?) {
            if ids.is_empty() {
                continue;
            }
            let items: Vec<Value> = ids.iter().cloned().map(Value::from).collect();
            match config.add_to_nested_list(&format!("measurement/{keys_name}"), &items) {
                Ok(added) => self.meter_keys_changed |= added,
                // E.g. a measurement channel of another unit under the same key. The other
                // meters and the rest of the acquisition go on.
                Err(error) => notes.add(
                    Kind::Meters,
                    &format!(
                        "Cannot register the meters {} in {keys_name}: {}",
                        Value::List(items).repr(),
                        Error::from_model(error)
                    ),
                ),
            }
        }
        Ok(())
    }

    /// `_acquire_data`. All readings are momentary values, also those of the meters: they
    /// are stored at the unrounded time of the run, so that their age is right and no
    /// energy moves to an earlier time.
    pub(crate) fn acquire(
        &mut self,
        mut client: HomeAssistant<'_>,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        observation: &DateTime,
        progress: &Progress,
        notes: &mut Diagnostics,
    ) -> Result<()> {
        self.register_meters(config, notes)?;
        // The live measurements get the new keys also if the rest of the stage is skipped.
        refresh_channels(config, measurement)?;
        progress(config, measurement);

        let sync = mapping(settings(config)?, "config_entity_ids");
        for (key, id) in &sync {
            record(notes, sync_setting(&client, config, key, id))?;
            // Also the server or the token of the next request can have changed.
            client = client.configured_by(config);
            progress(config, measurement);
        }

        // A mapping may itself have changed subsequent settings.
        let current = settings(config)?;
        let devices = mapping(current, "device_measurement_entity_ids");
        let meters = meter_groups(current);
        if !sync.is_empty() {
            refresh_channels(config, measurement)?;
        }
        if !devices.is_empty() {
            let keys = strings(
                &config
                    .get_nested_value("devices/measurement_keys")
                    .map_err(Error::from_model)?,
            );
            let registered = Registered::new(&keys);
            for (key, id) in &devices {
                let resolved = registered.resolve(key, self, notes);
                if !id.is_empty() {
                    let unit = expected_unit(resolved);
                    record(
                        notes,
                        measure(&client, measurement, observation, resolved, id, unit),
                    )?;
                    progress(config, measurement);
                }
            }
        }
        for id in meters.iter().flat_map(|(ids, _)| ids) {
            record(
                notes,
                measure(&client, measurement, observation, id, id, Some("kWh")),
            )?;
            progress(config, measurement);
        }
        Ok(())
    }

    /// `_dispatch_control`: the active solution values and instructions, except for the
    /// entities MQTT publishes (`by_mqtt` of a solution key or, with `true`, a device).
    pub(crate) fn dispatch(
        &mut self,
        client: &HomeAssistant<'_>,
        config: &ConfigEos,
        plan: &Value,
        solution: Option<&OptimizationSolution>,
        by_mqtt: &dyn Fn(&str, bool) -> bool,
        notes: &mut Diagnostics,
    ) -> Result<()> {
        let settings = settings(config)?;
        // None or outdated: Home Assistant keeps the last values.
        let values = active_solution_values(solution)?;
        if !values.is_empty() {
            self.known_solution_keys
                .extend(values.iter().map(|(key, _)| key.clone()));
            for id in strings(field(settings, "solution_entity_ids")) {
                let key = id.strip_prefix(PREFIX).unwrap_or(&id);
                if by_mqtt(key, false) {
                    continue;
                }
                if self.known_solution_keys.insert(key.to_owned()) {
                    notes.add(
                        Kind::SolutionKey,
                        &format!(
                            "The solution has no value '{key}' for the entity '{id}', which is \
                             set to unknown. Check the name in \
                             adapter.homeassistant.solution_entity_ids, unless the value exists \
                             only at times, e.g. a PV charge limit."
                        ),
                    );
                }
                // E.g. no PV charge limit any more: do not keep the last one.
                let value = values
                    .iter()
                    .find(|(known, value)| known == key && !matches!(value, Value::None))
                    .map_or_else(|| "unknown".into(), |(_, value)| value.clone());
                record(notes, client.set_entity_state(&id, value, None))?;
            }
        }

        let states = active_instruction_states(plan)?;
        for id in strings(field(settings, "device_instruction_entity_ids")) {
            let resource = id.strip_prefix(PREFIX).unwrap_or(&id);
            let Some((_, (mode, attributes))) = states.iter().find(|(known, _)| known == resource)
            else {
                continue;
            };
            if by_mqtt(resource, true) {
                continue;
            }
            record(
                notes,
                client.set_entity_state(&id, mode.as_str().into(), Some(attributes.clone())),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use super::{EntityIds, Registered, State};
    use crate::Error;
    use crate::diagnostics::Diagnostics;

    #[test]
    fn exact_keys_win_and_ambiguous_aliases_are_never_guessed() {
        let keys = ["bat-1-soc", "bat_1-soc", "other_key", "other-key"].map(String::from);
        let registered = Registered::new(&keys);
        let (mut state, mut notes) = (State::default(), Diagnostics::default());
        for key in ["bat-1-soc", "other_key", "custom"] {
            assert_eq!(registered.resolve(key, &mut state, &mut notes), key);
        }
        assert!(notes.all().is_empty());
        assert_eq!(
            registered.resolve("bat_1_soc", &mut state, &mut notes),
            "bat_1_soc"
        );
        assert!(notes.all()[0].message.contains("Ambiguous"));
    }

    /// `test_homeassistant.py` checks the same times.
    #[test]
    fn entity_ids_are_kept_and_a_failure_is_not_repeated_at_once() {
        let begin = Instant::now();
        let seconds = Cell::new(0);
        let clock = || begin + Duration::from_secs(seconds.get());
        let ids = EntityIds::default();
        let requests = Cell::new(0);
        let get = |at: u64, takes: u64, answer: Option<&str>| {
            seconds.set(at);
            ids.get(clock, || {
                requests.set(requests.get() + 1);
                seconds.set(at + takes);
                answer
                    .map(|id| vec![id.to_owned()])
                    .ok_or_else(|| Error::runtime("offline"))
            })
        };
        assert_eq!(get(0, 10, Some("a")), ["a"]);
        assert_eq!(get(69, 0, Some("b")), ["a"]);
        assert_eq!(get(70, 0, None), [""; 0]);
        assert_eq!(get(99, 0, Some("b")), [""; 0]);
        assert_eq!(get(100, 0, Some("b")), ["b"]);
        assert_eq!(requests.get(), 3);
    }
}
