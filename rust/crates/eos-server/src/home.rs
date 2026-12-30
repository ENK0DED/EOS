//! `GET /v1/homeassistant/home`: the entities of Home Assistant with their names and rooms, and
//! its energy settings, from which the settings pages offer a choice. Our own addition, the
//! reference has no such endpoint. Reading changes nothing in Home Assistant.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eos_http::{
    app::{HandlerResult, Reply},
    problem::{EosProblem, Raised},
    response::Response,
};
use eos_requests::{Arguments, Seconds, Timeout, Transport, WebSocket};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

/// The path of the endpoint.
pub(crate) const PATH: &str = "/v1/homeassistant/home";

/// How long a client waits at most.
pub(crate) const LIMIT: Duration = Duration::from_secs(15);

/// When the commands over the WebSocket end, counted from the start: before [`LIMIT`], so that
/// the entities are still answered without them.
const COMMANDS_UNTIL: Duration = Duration::from_secs(12);

/// How long the commands take at most.
const COMMANDS: Duration = Duration::from_secs(8);

/// The most bytes of one answer of Home Assistant and of our own answer.
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The most characters of a name. A state of Home Assistant has at most 255.
const MAX_TEXT: usize = 255;

/// The domains that can deliver a measurement, a setting or a device for EOS.
const DOMAINS: [&str; 11] = [
    "sensor",
    "binary_sensor",
    "number",
    "input_number",
    "input_boolean",
    "switch",
    "climate",
    "water_heater",
    "person",
    "device_tracker",
    "weather",
];

/// Parts of an id that belong to a position or an address in the state.
const PLACES: [&str; 3] = ["latitude", "longitude", "geocoded_location"];

/// One entity.
#[derive(Debug, Serialize)]
pub struct Entity {
    entity_id: String,
    name: String,
    area: Option<String>,
    device: Option<String>,
    integration: Option<String>,
    unit: Option<String>,
    device_class: Option<String>,
    state_class: Option<String>,
    state: String,
    changed: Option<String>,
}

/// The answer of the endpoint.
#[derive(Debug, Serialize)]
pub struct Home {
    entities: Vec<Entity>,
    energy: Option<Energy>,
    country: Option<String>,
    currency: Option<String>,
}

/// The settings of the energy dashboard (`energy/get_prefs`).
#[derive(Debug, Deserialize, Serialize)]
struct Energy {
    #[serde(default, deserialize_with = "sources")]
    energy_sources: Vec<Value>,
    #[serde(default, deserialize_with = "devices")]
    device_consumption: Vec<Value>,
}

/// The items of a list that have the expected form. One of another form, for example of a broken
/// integration, must not cost all others.
struct Readable<T>(Vec<T>);

impl<T> Default for Readable<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Readable<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<&RawValue>::deserialize(deserializer)?;
        let read = |item: &RawValue| serde_json::from_str(item.get()).ok();
        Ok(Self(items.into_iter().filter_map(read).collect()))
    }
}

/// The objects of a list whose `key` is a text where it is present, as the page expects it.
fn objects_with<'de, D: Deserializer<'de>>(
    deserializer: D,
    key: &str,
) -> Result<Vec<Value>, D::Error> {
    let Value::Array(mut items) = Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    items.retain(|item| {
        item.as_object()
            .is_some_and(|fields| fields.get(key).is_none_or(Value::is_string))
    });
    Ok(items)
}

fn sources<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Value>, D::Error> {
    let mut found = objects_with(deserializer, "type")?;
    // Older versions of Home Assistant keep the meters of a grid in lists.
    for fields in found.iter_mut().filter_map(Value::as_object_mut) {
        for direction in ["flow_from", "flow_to"] {
            match fields.get_mut(direction) {
                Some(Value::Array(flows)) => flows.retain(Value::is_object),
                Some(_) => drop(fields.remove(direction)),
                None => {}
            }
        }
    }
    Ok(found)
}

fn devices<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Value>, D::Error> {
    objects_with(deserializer, "stat_consumption")
}

/// A text, or `None` for everything else: a template may give an attribute any type.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(text) if !text.trim().is_empty() => {
            Some(text.trim().chars().take(MAX_TEXT).collect())
        }
        _ => None,
    })
}

/// An entry of `GET <api>/states`. Attributes that are not named here are dropped at once.
#[derive(Deserialize)]
struct State {
    entity_id: String,
    #[serde(default, deserialize_with = "text")]
    state: Option<String>,
    #[serde(default, deserialize_with = "text")]
    last_updated: Option<String>,
    attributes: Option<Attributes>,
}

#[derive(Default, Deserialize)]
struct Attributes {
    #[serde(default, deserialize_with = "text")]
    friendly_name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    unit_of_measurement: Option<String>,
    #[serde(default, deserialize_with = "text")]
    device_class: Option<String>,
    #[serde(default, deserialize_with = "text")]
    state_class: Option<String>,
}

#[derive(Deserialize)]
struct Area {
    area_id: String,
    #[serde(default, deserialize_with = "text")]
    name: Option<String>,
}

#[derive(Deserialize)]
struct Device {
    id: String,
    #[serde(default, deserialize_with = "text")]
    area_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    name_by_user: Option<String>,
}

#[derive(Deserialize)]
struct Registered {
    entity_id: String,
    #[serde(default, deserialize_with = "text")]
    area_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    device_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    platform: Option<String>,
    #[serde(default, deserialize_with = "text")]
    unique_id: Option<String>,
    #[serde(default)]
    hidden_by: Option<IgnoredAny>,
    #[serde(default)]
    disabled_by: Option<IgnoredAny>,
}

/// The part of the configuration of Home Assistant that is no private data.
#[derive(Default, Deserialize)]
struct Settings {
    #[serde(default, deserialize_with = "text")]
    country: Option<String>,
    #[serde(default, deserialize_with = "text")]
    currency: Option<String>,
}

/// What only the WebSocket tells. Empty where a command failed.
#[derive(Default)]
struct Registries {
    areas: Readable<Area>,
    devices: Readable<Device>,
    entities: Readable<Registered>,
    energy: Option<Energy>,
}

/// `GET <url>` as JSON. `None` for every failure.
fn read<T: DeserializeOwned>(
    transport: &dyn Transport,
    url: &str,
    token: &str,
    timeout: Timeout,
) -> Option<T> {
    let arguments = Arguments {
        headers: Some(vec![
            ("Authorization".into(), Some(format!("Bearer {token}"))),
            ("Content-Type".into(), Some("application/json".into())),
        ]),
        timeout,
        // The token must not follow to another address.
        allow_redirects: Some(false),
        ..Arguments::default()
    };
    let response = eos_requests::get(transport, url, &arguments).ok()?;
    if response.status_code != 200 || response.content.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&response.content).ok()
}

/// The WebSocket that belongs to the REST API `api`.
fn websocket_url(api: &str) -> Option<String> {
    if api == eos_adapter::CORE_API {
        return Some("ws://supervisor/core/websocket".to_owned());
    }
    let (scheme, rest) = api.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => "ws",
        "https" => "wss",
        _ => return None,
    };
    Some(format!("{scheme}://{rest}/websocket"))
}

/// A message of Home Assistant. The result stays text until its type is known.
#[derive(Deserialize)]
struct Message<'a> {
    #[serde(rename = "type")]
    kind: String,
    id: Option<usize>,
    #[serde(default)]
    success: bool,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
}

fn log_in(socket: &mut WebSocket, token: &str) -> Option<()> {
    for (expected, reply) in [
        (
            "auth_required",
            Some(json!({"type": "auth", "access_token": token})),
        ),
        ("auth_ok", None),
    ] {
        let message = socket.receive().ok()?;
        let message: Message = serde_json::from_str(&message).ok()?;
        if message.kind != expected {
            return None;
        }
        if let Some(reply) = reply {
            socket.send(&reply.to_string()).ok()?;
        }
    }
    Some(())
}

/// The registries and the energy settings. A command that fails or comes too late leaves its
/// part empty.
fn read_registries(
    transport: &dyn Transport,
    api: &str,
    token: &str,
    deadline: Instant,
) -> Option<Registries> {
    // Commands that only read. Their ids are their positions, from 1.
    const COMMANDS: [&str; 4] = [
        "config/area_registry/list",
        "config/device_registry/list",
        "config/entity_registry/list",
        "energy/get_prefs",
    ];
    let mut socket = transport.websocket(&websocket_url(api)?, deadline).ok()?;
    log_in(&mut socket, token)?;
    for (index, command) in COMMANDS.iter().enumerate() {
        let command = json!({"id": index + 1, "type": command});
        socket.send(&command.to_string()).ok()?;
    }
    fn parse<T: DeserializeOwned + Default>(result: &str) -> T {
        serde_json::from_str(result).unwrap_or_default()
    }
    let mut found = Registries::default();
    let mut open = COMMANDS.len();
    while open > 0 {
        let Ok(message) = socket.receive() else {
            return Some(found);
        };
        let Ok(message) = serde_json::from_str::<Message>(&message) else {
            return Some(found);
        };
        if message.kind != "result" {
            continue;
        }
        open -= 1;
        // `energy/get_prefs` fails with `not_found` without an energy dashboard.
        let Some(result) = message.result.filter(|_| message.success) else {
            continue;
        };
        match message.id {
            Some(1) => found.areas = parse(result.get()),
            Some(2) => found.devices = parse(result.get()),
            Some(3) => found.entities = parse(result.get()),
            Some(4) => found.energy = parse(result.get()),
            _ => {}
        }
    }
    socket.close();
    Some(found)
}

/// Whether the state tells where somebody or something is.
fn tells_a_place(state: &State, registered: Option<&Registered>) -> bool {
    let unique_id = registered.and_then(|entry| entry.unique_id.as_deref());
    let named = [Some(state.entity_id.as_str()), unique_id]
        .into_iter()
        .flatten()
        .any(|id| PLACES.iter().any(|place| id.contains(place)));
    // "48.137, 11.575"
    let pair = state.state.as_deref().and_then(|text| text.split_once(','));
    let degrees = |text: &str| {
        text.contains('.') && text.trim().trim_matches(['(', ')']).parse::<f64>().is_ok()
    };
    named || pair.is_some_and(|(first, second)| degrees(first) && degrees(second))
}

fn combine(states: Readable<State>, registries: Registries, settings: Settings) -> Home {
    let areas: HashMap<_, _> = registries
        .areas
        .0
        .into_iter()
        .map(|area| (area.area_id, area.name))
        .collect();
    let devices: HashMap<_, _> = registries
        .devices
        .0
        .iter()
        .map(|device| (device.id.as_str(), device))
        .collect();
    let registered: HashMap<_, _> = registries
        .entities
        .0
        .iter()
        .map(|entry| (entry.entity_id.as_str(), entry))
        .collect();
    let mut entities: Vec<_> = states
        .0
        .into_iter()
        .filter_map(|state| {
            let (domain, _) = state.entity_id.split_once('.')?;
            let entry = registered.get(state.entity_id.as_str()).copied();
            let shown = DOMAINS.contains(&domain)
                && entry.is_none_or(|e| e.hidden_by.is_none() && e.disabled_by.is_none())
                && !tells_a_place(&state, entry);
            if !shown {
                return None;
            }
            let device = entry
                .and_then(|entry| entry.device_id.as_deref())
                .and_then(|id| devices.get(id).copied());
            let area = entry
                .and_then(|entry| entry.area_id.as_ref())
                .or_else(|| device?.area_id.as_ref())
                .and_then(|id| areas.get(id)?.clone());
            let mut value = state.state.unwrap_or_default();
            let mut attributes = state.attributes.unwrap_or_default();
            let name = attributes.friendly_name.take();
            if matches!(domain, "person" | "device_tracker") {
                // Another state names the zone somebody is in.
                if !matches!(value.as_str(), "home" | "unknown" | "unavailable") {
                    value = "not_home".to_owned();
                }
                attributes = Attributes::default();
            }
            Some(Entity {
                name: name.unwrap_or_else(|| state.entity_id.clone()),
                area,
                device: device.and_then(|d| d.name_by_user.clone().or_else(|| d.name.clone())),
                integration: entry.and_then(|entry| entry.platform.clone()),
                unit: attributes.unit_of_measurement,
                device_class: attributes.device_class,
                state_class: attributes.state_class,
                state: value,
                changed: state.last_updated,
                entity_id: state.entity_id,
            })
        })
        .collect();
    entities.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
    Home {
        entities,
        energy: registries.energy,
        country: settings.country,
        currency: settings.currency,
    }
}

/// The home as Home Assistant describes it. `None` if it does not tell its entities: the
/// address, the token and the answer are private. Without the WebSocket the rooms, devices,
/// integrations and energy settings are missing.
#[must_use]
pub fn read_home(transport: &dyn Transport, api: &str, token: &str) -> Option<Home> {
    let started = Instant::now();
    let timeout = Timeout::pair(Some(Seconds::Int(3)), Some(Seconds::Int(7)));
    let states = read(transport, &format!("{api}/states"), token, timeout)?;
    let timeout = Timeout::both(Seconds::Int(1));
    let settings = read(transport, &format!("{api}/config"), token, timeout).unwrap_or_default();
    let deadline = (started + COMMANDS_UNTIL).min(Instant::now() + COMMANDS);
    let registries = read_registries(transport, api, token, deadline).unwrap_or_default();
    Some(combine(states, registries, settings))
}

fn unavailable() -> Raised {
    EosProblem::new(
        502,
        "Home Assistant entities unavailable",
        "Could not read the entities from Home Assistant.",
    )
    .into()
}

/// `GET /v1/homeassistant/home` with the result of [`eos_adapter::adapter_access`]. It waits
/// for Home Assistant.
pub(crate) fn handle(access: Option<(String, String)>, transport: &dyn Transport) -> HandlerResult {
    let (api, token) = access.ok_or_else(crate::location::no_access)?;
    let home = read_home(transport, &api, &token).ok_or_else(unavailable)?;
    let body = serde_json::to_vec(&home).map_err(|_| unavailable())?;
    if body.len() > MAX_BYTES {
        return Err(unavailable());
    }
    Ok(Reply::Response(Response::json_bytes(
        200,
        body,
        &[("cache-control", "no-store")],
    )))
}

/// The answer of `work`, or a failure after `limit`: a server that sends slowly can keep the
/// work itself much longer.
pub(crate) async fn within(
    limit: Duration,
    work: impl Future<Output = HandlerResult>,
) -> HandlerResult {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(unavailable()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_websocket_belongs_to_the_api() {
        for (api, expected) in [
            (
                "http://supervisor/core/api",
                Some("ws://supervisor/core/websocket"),
            ),
            (
                "http://ha.test:8123/api",
                Some("ws://ha.test:8123/api/websocket"),
            ),
            ("HTTPS://ha.test/api", Some("wss://ha.test/api/websocket")),
            ("ftp://ha.test/api", None),
        ] {
            assert_eq!(websocket_url(api).as_deref(), expected);
        }
    }

    /// Every `GET` gets an empty list. It has no WebSocket.
    struct Empty;

    impl Transport for Empty {
        fn send(
            &self,
            _: &mut eos_requests::Pools,
            _: &eos_requests::PreparedRequest,
            _: &Timeout,
        ) -> eos_requests::Result<eos_requests::Reply> {
            Ok(eos_requests::Reply {
                status: 200,
                reason: "OK".into(),
                headers: eos_requests::Headers::default(),
                body: eos_requests::Body::content(b"[]".to_vec()),
            })
        }
    }

    #[test]
    fn the_answer_needs_access_and_is_not_stored() {
        let Err(Raised::Problem(problem)) = handle(None, &Empty) else {
            panic!("expected a problem")
        };
        assert_eq!(problem.status, 503);
        let access = Some(("http://ha.test/api".to_owned(), "test-token".to_owned()));
        let Ok(Reply::Response(response)) = handle(access, &Empty) else {
            panic!("expected an answer")
        };
        assert_eq!(
            String::from_utf8_lossy(&response.body),
            r#"{"entities":[],"energy":null,"country":null,"currency":null}"#
        );
        let stored = ("cache-control".into(), b"no-store".to_vec());
        assert!(response.headers.contains(&stored));
    }

    #[tokio::test]
    async fn a_client_does_not_wait_longer_than_the_limit() {
        let never = std::future::pending::<HandlerResult>();
        let answer = within(Duration::from_millis(1), never).await;
        let Err(Raised::Problem(problem)) = answer else {
            panic!("expected a problem")
        };
        assert_eq!(problem.status, 502);
    }
}
