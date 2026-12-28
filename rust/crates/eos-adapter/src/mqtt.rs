//! `adapter/mqtt.py`: the active solution values and instructions on an MQTT broker, with
//! Home Assistant discovery. `eos-mqtt` holds the connection.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eos_config::config::ConfigEos;
use eos_coremodel::pyjson::{DumpsOptions, dumps};
use eos_data::timestamp::datetime_utc;
use eos_loadfeed::support::{check_body, field, http_error, list};
use eos_mqtt::{Connect, Connection, Delivery, Event, Message, Options};
use eos_optimization::solution::OptimizationSolution;
use eos_providersettings::adapter::mqtt::{DEFAULT_BASE_TOPIC, idna_host};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};

use crate::adapterabc::{Stop, check_stop};
use crate::diagnostics::{Diagnostics, Kind};
use crate::dispatch::{active_instruction_states, active_solution_values};
use crate::{Error, Result};

/// The MQTT service of the Supervisor.
const SUPERVISOR_MQTT: &str = "http://supervisor/services/mqtt";

const DEFAULT_PORT: u16 = 1883;

/// `LAST_UPDATE_OBJECT_ID`: the entity with the time of the last run that published values.
const LAST_UPDATE_OBJECT_ID: &str = "eos_last_update";

/// No attempt for this time after a refused login or a broker that could not be resolved.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// The level of a [`Log`] message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// `logger.info`.
    Info,
    /// `logger.warning`.
    Warning,
    /// `logger.error`.
    Error,
}

/// Takes the messages about the connection. Called on the worker and on the network thread
/// of the connection. The texts hold no login and no address.
pub type Log = Arc<dyn Fn(Severity, &str) + Send + Sync>;

/// `MQTTAdapterCommonSettings` as the publisher uses them.
#[derive(Clone, PartialEq, Eq)]
struct Settings {
    host: Option<String>,
    port: Option<u16>,
    username: Option<String>,
    password: Option<String>,
    discovery_prefix: String,
    base_topic: String,
    homeassistant_discovery: bool,
}

/// `solution_keys` and `device_ids`: read per run, no new connection needed.
struct Filters {
    solution_keys: Option<Vec<String>>,
    device_ids: Option<Vec<String>>,
}

impl Filters {
    /// `_selected`: whether a solution key or device identifier is published. `date_time` is
    /// the start of the interval, no solution value.
    fn selected(&self, key: &str, device: bool) -> bool {
        let keys = if device {
            &self.device_ids
        } else if key == "date_time" {
            return false;
        } else {
            &self.solution_keys
        };
        keys.as_ref()
            .is_none_or(|keys| keys.iter().any(|known| known == key))
    }
}

fn settings(config: &ConfigEos) -> (Settings, Filters) {
    let values = field(field(config.instance(), "adapter"), "mqtt");
    let text = |name| field(values, name).as_str_like().map(str::to_owned);
    let texts = |name| match field(values, name) {
        Value::None => None,
        items => Some(
            list(items)
                .iter()
                .filter_map(Value::as_str_like)
                .map(str::to_owned)
                .collect(),
        ),
    };
    let port = match field(values, "port") {
        Value::Int(port) => port.as_i64().and_then(|port| u16::try_from(port).ok()),
        _ => None,
    };
    (
        Settings {
            host: text("host"),
            port,
            username: text("username"),
            password: text("password"),
            discovery_prefix: text("discovery_prefix").unwrap_or_default(),
            base_topic: text("base_topic").unwrap_or_default(),
            homeassistant_discovery: matches!(
                field(values, "homeassistant_discovery"),
                Value::Bool(true)
            ),
        },
        Filters {
            solution_keys: texts("solution_keys"),
            device_ids: texts("device_ids"),
        },
    )
}

impl Settings {
    /// `broker_known`: a configured host or the Supervisor.
    fn broker_known(&self, supervisor_token: Option<&str>) -> bool {
        self.host.as_deref().is_some_and(|host| !host.is_empty())
            || supervisor_token.is_some_and(|token| !token.is_empty())
    }

    /// `resolve_broker`: the configured broker with the configured port and login, else the
    /// one of the Supervisor with the port and login it provides.
    fn resolve_broker(
        &self,
        transport: &dyn Transport,
        supervisor_token: Option<&str>,
    ) -> Result<Broker> {
        if let Some(host) = self.host.as_ref().filter(|host| !host.is_empty()) {
            return Ok(Broker {
                host: host.clone(),
                port: self.port.unwrap_or(DEFAULT_PORT),
                username: self.username.clone(),
                password: self.password.clone(),
            });
        }
        let token = supervisor_token
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                Error::runtime("No MQTT host configured and no SUPERVISOR_TOKEN available.")
            })?;
        let args = Arguments {
            headers: Some(vec![(
                "Authorization".into(),
                Some(format!("Bearer {token}")),
            )]),
            timeout: Timeout::both(Seconds::Int(10)),
            ..Arguments::default()
        };
        let response = eos_requests::get(transport, SUPERVISOR_MQTT, &args).map_err(http_error)?;
        response.raise_for_status().map_err(http_error)?;
        check_body(&response.content)?;
        let answer = response.json().map_err(http_error)?;
        let data = field(&answer, "data");
        let text = |name| field(data, name).as_str_like().map(str::to_owned);
        let port = match field(data, "port") {
            Value::None => DEFAULT_PORT,
            Value::Int(port) => match port.as_i64().map(u16::try_from) {
                Some(Ok(0)) => DEFAULT_PORT,
                Some(Ok(port)) => port,
                _ => return Err(Error::value("Invalid port of the MQTT service")),
            },
            _ => return Err(Error::type_error("Invalid port of the MQTT service")),
        };
        Ok(Broker {
            host: text("host").ok_or_else(|| Error::key("host"))?,
            port,
            username: text("username"),
            password: text("password"),
        })
    }
}

/// The connection data of a broker.
struct Broker {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
}

/// `discovery_node_id`: the base topic with every character other than letters, digits, `_`
/// and `-` replaced, as Home Assistant accepts in discovery topics.
#[must_use]
pub fn discovery_node_id(base_topic: &str) -> String {
    base_topic
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
            _ => '_',
        })
        .collect()
}

/// `_SUFFIX_FIELDS`: the discovery fields by the suffix of the solution key. Unit and state
/// class give Home Assistant history graphs and long-term statistics.
fn suffix_fields(object_id: &str) -> Vec<(&'static str, Value)> {
    let precision = |digits: i64| ("suggested_display_precision", Value::from(digits));
    let class = ("state_class", "measurement".into());
    if object_id.ends_with("_energy_wh") {
        vec![("unit_of_measurement", "Wh".into()), class, precision(0)]
    } else if object_id.ends_with("_amt") {
        vec![class, precision(2)]
    } else if object_id.ends_with("_factor") {
        vec![class]
    } else {
        vec![]
    }
}

/// What the network thread tells about the connection.
#[derive(Default)]
struct Health {
    /// The login was refused; the next publication drops the connection.
    refused: AtomicBool,
    /// No connection, or it was lost. Nothing is queued meanwhile: the next run publishes
    /// the retained values again, so a backlog of old ones is useless.
    offline: AtomicBool,
    /// No broker, or it refused the login; cleared by the next accepted login.
    failed: AtomicBool,
    /// No new attempt before this moment.
    retry_after: Mutex<Duration>,
}

impl Health {
    fn retry_after(&self) -> Duration {
        *self
            .retry_after
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn pause(&self, now: Duration) {
        *self
            .retry_after
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = now + RETRY_AFTER;
        self.failed.store(true, Relaxed);
    }

    /// `_set_offline`: one message per outage, not one per attempt.
    fn set_offline(&self, log: &Log, message: &str) {
        if !self.offline.swap(true, Relaxed) {
            log(Severity::Warning, message);
        }
    }

    /// `_on_connect`, `_on_disconnect` and `_on_connect_fail`, on the network thread.
    fn event(&self, event: Event, now: Duration, log: &Log) {
        match event {
            Event::Connected => {
                if self.offline.swap(false, Relaxed) {
                    log(Severity::Info, "MQTT broker connected again");
                }
                self.failed.store(false, Relaxed);
            }
            Event::Refused(reason) => {
                log(
                    Severity::Error,
                    &format!("MQTT broker refused connection: {reason}"),
                );
                self.pause(now);
                self.refused.store(true, Relaxed);
            }
            Event::Disconnected(reason) => {
                self.set_offline(log, &format!("MQTT disconnected: {reason}"));
            }
            Event::Unreachable => {
                self.set_offline(log, "MQTT broker not reachable, retrying in the background")
            }
        }
    }
}

/// `SentMessage`: a message handed to the connection of that number.
struct Sent {
    connection: u64,
    delivery: Delivery,
}

/// `MQTTPublisher`: entities with Home Assistant discovery, QoS 1 and retained.
struct Publisher {
    settings: Settings,
    connection: Option<Box<dyn Connection>>,
    /// Counts the connections of this publisher.
    number: u64,
    health: Arc<Health>,
    node_id: String,
    device_name: String,
}

impl Publisher {
    /// `number`: the last connection number of a former publisher.
    fn new(settings: Settings, number: u64) -> Self {
        // The default instance keeps the device of existing installations.
        let device_name = if settings.base_topic == DEFAULT_BASE_TOPIC {
            "Akkudoktor EOS".to_owned()
        } else {
            format!("Akkudoktor EOS ({})", settings.base_topic)
        };
        Self {
            node_id: discovery_node_id(&settings.base_topic),
            device_name,
            settings,
            connection: None,
            number,
            health: Arc::default(),
        }
    }

    /// `failing`: publishing is known to fail.
    fn failing(&self) -> bool {
        self.health.offline.load(Relaxed) || self.health.failed.load(Relaxed)
    }

    /// `delivered`: `Some(true)` confirmed, `None` still queued, `Some(false)` lost because
    /// its connection was closed or the login refused.
    fn delivered(&self, sent: &Sent) -> Option<bool> {
        if sent.delivery.is_confirmed() {
            return Some(true);
        }
        let current = self.connection.is_some() && sent.connection == self.number;
        (!current || self.health.refused.load(Relaxed)).then_some(false)
    }

    /// `_connect`: in the background; the messages of the caller wait for the login.
    fn connect(&mut self, network: &Network<'_>) -> Result<()> {
        let broker = self
            .settings
            .resolve_broker(network.transport, network.supervisor_token)?;
        let host = idna_host(&broker.host)
            .ok_or_else(|| Error::new("UnicodeError", "Invalid host name of the MQTT broker"))?;
        let status = |payload: &str| Message {
            topic: format!("{}/status", self.settings.base_topic),
            payload: payload.to_owned(),
        };
        let options = Options {
            host,
            port: broker.port,
            login: broker
                .username
                .filter(|name| !name.is_empty())
                .map(|name| (name, broker.password)),
            greeting: status("online"),
            farewell: status("offline"),
        };
        // The outage of a former connection must not drop this run. Its thread is gone.
        self.health.offline.store(false, Relaxed);
        let (health, log) = (Arc::clone(&self.health), Arc::clone(network.log));
        let clock = Arc::clone(network.connector);
        let listener = Box::new(move |event| health.event(event, clock.monotonic(), &log));
        self.number += 1;
        self.connection = Some(
            network
                .connector
                .connect(options, listener)
                .map_err(|error| Error::new("RuntimeError", error.to_string()))?,
        );
        Ok(())
    }

    /// `publish_entity`: the discovery configuration, the state and the attributes. An
    /// unchanged value gives unchanged messages, so Home Assistant sees no change. An error
    /// is noted and does not stop the others. The state message, or `None` if none was sent.
    fn publish_entity(
        &mut self,
        network: &Network<'_>,
        entity: &Entity,
        notes: &mut Diagnostics,
    ) -> Option<Sent> {
        let mut sent = None;
        if let Err(error) = self.try_publish(network, entity, &mut sent) {
            notes.add(
                Kind::Mqtt,
                &format!("MQTT publish of {} failed: {error}", entity.object_id),
            );
        }
        sent
    }

    fn try_publish(
        &mut self,
        network: &Network<'_>,
        entity: &Entity,
        sent: &mut Option<Sent>,
    ) -> Result<()> {
        if self.health.refused.swap(false, Relaxed) {
            // Ask for the broker again: the login of the Supervisor may have changed.
            self.connection = None;
        }
        if self.connection.is_none() {
            let now = network.connector.monotonic();
            if now < self.health.retry_after() {
                return Ok(());
            }
            if let Err(error) = self.connect(network) {
                self.health.pause(network.connector.monotonic());
                return Err(error);
            }
        }
        let Some(connection) = &self.connection else {
            return Ok(());
        };
        if self.health.offline.load(Relaxed) {
            return Ok(());
        }
        let publish = |topic: String, payload: String| {
            connection
                .publish(Message { topic, payload })
                .map_err(|error| Error::value(error.0))
        };
        let id = &entity.object_id;
        let base = format!("{}/{id}", self.settings.base_topic);
        // At every run: the retained configuration may have been cleared, e.g. to remove the
        // entity.
        if self.settings.homeassistant_discovery {
            publish(
                format!(
                    "{}/sensor/{}/{id}/config",
                    self.settings.discovery_prefix, self.node_id
                ),
                json(self.discovery(entity, &base))?,
            )?;
        }
        let state = match &entity.state {
            Value::None => "None".to_owned(),
            state => state.str(),
        };
        *sent = Some(Sent {
            connection: self.number,
            delivery: publish(format!("{base}/state"), state)?,
        });
        publish(
            format!("{base}/attributes"),
            json(entity.attributes.clone())?,
        )?;
        Ok(())
    }

    fn discovery(&self, entity: &Entity, base: &str) -> Dict {
        let id = &entity.object_id;
        let name = id.strip_prefix("eos_").unwrap_or(id).replace('_', " ");
        let device = Dict::from_str_pairs(vec![
            (
                "identifiers".into(),
                Value::List(vec![format!("akkudoktor_{}", self.node_id).into()]),
            ),
            ("name".into(), self.device_name.as_str().into()),
            ("manufacturer".into(), "Akkudoktor".into()),
        ]);
        let mut config = Dict::from_str_pairs(vec![
            (
                "unique_id".into(),
                format!("akkudoktor_{}_{id}", self.node_id).into(),
            ),
            ("default_entity_id".into(), format!("sensor.{id}").into()),
            ("name".into(), name.into()),
            ("state_topic".into(), format!("{base}/state").into()),
            (
                "json_attributes_topic".into(),
                format!("{base}/attributes").into(),
            ),
            ("device".into(), Value::Dict(device)),
        ]);
        // The states of instructions are texts.
        if !matches!(entity.state, Value::Str(_)) {
            for (key, value) in suffix_fields(id) {
                config.insert(key.into(), value);
            }
        }
        if id == LAST_UPDATE_OBJECT_ID {
            config.insert("device_class".into(), "timestamp".into());
        }
        config
    }
}

/// `json.dumps(value)`.
fn json(value: Dict) -> Result<String> {
    dumps(&Value::Dict(value), &DumpsOptions::default()).map_err(Error::from_core)
}

struct Entity {
    object_id: String,
    state: Value,
    attributes: Dict,
}

/// What a publication needs from outside.
pub(crate) struct Network<'a> {
    pub connector: &'a Arc<dyn Connect>,
    pub transport: &'a dyn Transport,
    pub supervisor_token: Option<&'a str>,
    pub log: &'a Log,
    pub stop: &'a Stop,
}

/// A solution key, whether the solution contained it, and its message without confirmation.
struct Unconfirmed {
    key: String,
    in_solution: bool,
    sent: Sent,
}

/// `MQTTAdapter` across the stages.
#[derive(Default)]
pub(crate) struct State {
    publisher: Option<Publisher>,
    /// Counts the connections of all publishers.
    connections: u64,
    /// Solution keys with a value on the broker, to send `None` once when the solution
    /// drops one.
    published_solution_keys: BTreeSet<String>,
    unconfirmed: Vec<Unconfirmed>,
    /// The broker and topics the two above belong to.
    published_to: Option<(Option<String>, Option<u16>, String, String)>,
}

impl State {
    /// Close the connection: MQTT is not selected any more, its settings changed, or the
    /// server ends.
    pub fn stop(&mut self) {
        if let Some(mut publisher) = self.publisher.take() {
            self.connections = publisher.number;
            if let Some(mut connection) = publisher.connection.take() {
                connection.stop();
            }
        }
    }

    /// `publishes_to_homeassistant` for the entities of this run, with the state of the
    /// connection now: whether MQTT delivers a solution key or, with `true`, a device to
    /// Home Assistant, unless it is known to fail. Not yet connected counts as delivering:
    /// the Home Assistant adapter runs first, and entities it writes before the first
    /// discovery would take the entity identifiers.
    pub fn publishes_to_homeassistant(
        &self,
        config: &ConfigEos,
        enabled: bool,
        supervisor_token: Option<&str>,
    ) -> impl Fn(&str, bool) -> bool + use<'_> {
        let (settings, filters) = settings(config);
        let delivers =
            enabled && settings.homeassistant_discovery && settings.broker_known(supervisor_token);
        move |key, device| {
            delivers
                && !self.publisher.as_ref().is_some_and(Publisher::failing)
                && filters.selected(key, device)
        }
    }

    /// `_update_data` at control dispatch.
    pub fn dispatch(
        &mut self,
        network: &Network<'_>,
        config: &ConfigEos,
        plan: &Value,
        solution: Option<&OptimizationSolution>,
        notes: &mut Diagnostics,
    ) -> Result<()> {
        let (settings, filters) = settings(config);
        let mut publisher = self.take_publisher(settings, network.log);
        let outcome = self.publish(&mut publisher, network, &filters, plan, solution, notes);
        self.publisher = Some(publisher);
        outcome
    }

    /// `_get_publisher`: a new one when the connection settings changed.
    fn take_publisher(&mut self, settings: Settings, log: &Log) -> Publisher {
        if self
            .publisher
            .as_ref()
            .is_some_and(|publisher| publisher.settings != settings)
        {
            log(Severity::Info, "MQTT settings changed, reconnecting");
            self.stop();
        }
        self.publisher
            .take()
            .unwrap_or_else(|| Publisher::new(settings, self.connections))
    }

    fn publish(
        &mut self,
        publisher: &mut Publisher,
        network: &Network<'_>,
        filters: &Filters,
        plan: &Value,
        solution: Option<&OptimizationSolution>,
        notes: &mut Diagnostics,
    ) -> Result<()> {
        let on_broker = self.keys_on_broker(publisher);
        let mut values = active_solution_values(solution)?;
        let known = values.len();
        if !values.is_empty() {
            // E.g. no PV charge limit any more: the broker would keep the last one. Only
            // once: the discovery message would bring back an entity the user removed.
            let dropped: Vec<_> = on_broker
                .into_iter()
                .filter(|key| values.iter().all(|(known, _)| known != key))
                .collect();
            values.extend(dropped.into_iter().map(|key| (key, Value::None)));
        }
        let states = active_instruction_states(plan)?;
        let mut published = false;
        for (index, (key, state)) in values.into_iter().enumerate() {
            if !filters.selected(&key, false) {
                continue;
            }
            check_stop(network.stop)?;
            published = true;
            let entity = Entity {
                object_id: format!("eos_{key}"),
                state,
                attributes: Dict::new(),
            };
            if let Some(sent) = publisher.publish_entity(network, &entity, notes) {
                self.unconfirmed.push(Unconfirmed {
                    key,
                    in_solution: index < known,
                    sent,
                });
            }
        }
        for (device_id, (state, attributes)) in states {
            if !filters.selected(&device_id, true) {
                continue;
            }
            check_stop(network.stop)?;
            published = true;
            let entity = Entity {
                object_id: format!("eos_{device_id}"),
                state: state.into(),
                attributes,
            };
            publisher.publish_entity(network, &entity, notes);
        }
        if published {
            // The time of the run in its own entity: in the attributes of the others it
            // would change every entity at every run.
            let entity = Entity {
                object_id: LAST_UPDATE_OBJECT_ID.to_owned(),
                state: last_update()?.into(),
                attributes: Dict::new(),
            };
            publisher.publish_entity(network, &entity, notes);
        }
        Ok(())
    }

    /// `_keys_on_broker`: the solution keys with a value on the broker and no message that
    /// still waits. The broker answers after the run that sent a message, so its deliveries
    /// are taken over here. A lost message changes nothing: a lost `None` is sent again.
    fn keys_on_broker(&mut self, publisher: &Publisher) -> BTreeSet<String> {
        let settings = &publisher.settings;
        let target = (
            settings.host.clone(),
            settings.port,
            settings.base_topic.clone(),
            settings.discovery_prefix.clone(),
        );
        if self.published_to.as_ref() != Some(&target) {
            self.published_to = Some(target);
            self.published_solution_keys.clear();
            self.unconfirmed.clear();
        }
        let published = &mut self.published_solution_keys;
        self.unconfirmed
            .retain(|message| match publisher.delivered(&message.sent) {
                None => true,
                Some(delivered) => {
                    if delivered && message.in_solution {
                        published.insert(message.key.clone());
                    } else if delivered {
                        published.remove(&message.key);
                    }
                    false
                }
            });
        let mut keys = self.published_solution_keys.clone();
        for message in &self.unconfirmed {
            keys.remove(&message.key);
        }
        keys
    }
}

/// `to_datetime(in_timezone="UTC", as_string=True)`.
fn last_update() -> Result<String> {
    let now = eos_data::timestamp::now()?;
    Ok(datetime_utc(eos_data::timestamp::instant_us(&now)?)?.to_iso8601_string()?)
}
