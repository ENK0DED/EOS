//! Replay of `adapterstages/*` (`parity/targets/adapterstages.py`): the adapters at the two
//! stages of a run, with stand-ins for the HTTP transport and the connection to the broker.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_adapter::{
    Adapter, Log, ProviderIds, Severity, Stage, convert_to_expected_unit, discovery_node_id,
    expected_unit,
};
use eos_commonsettings::runtime::{FixedEnvironment, Runtime};
use eos_config::{classes::Sections, config::ConfigEos};
use eos_coremodel::pyjson::{DumpsOptions, dumps, loads};
use eos_data::{
    measurement::Measurement,
    timestamp::{datetime_utc, instant_us},
};
use eos_emplan::emplan::plan::energy_management_plan;
use eos_mqtt::{Connect, Connection, Delivery, Event, Listener, Message, Options, PublishError};
use eos_optimization::solution::{Column, Frame, OptimizationSolution};
use eos_parity::{Case, Map, Report, Value as Golden};
use eos_pydantic::{
    model::model_validate_json,
    value::{Dict, Value},
};
use eos_requests::{
    Body, Class, Error, Pools, PreparedRequest, Reply, Seconds, Timeout, Transport,
};
use eos_time::{
    context::{Clock, Context, with_context},
    tz::TzArg,
};
use std::sync::{Arc, Mutex, atomic::AtomicU64, atomic::Ordering::Relaxed};
use std::time::Duration;
use support::World;

type Shared<T> = Arc<Mutex<T>>;

fn take(list: &Shared<Vec<Golden>>) -> Golden {
    Golden::List(std::mem::take(&mut *list.lock().unwrap()))
}

fn texts(items: &[&str]) -> Golden {
    Golden::list(items.iter().copied())
}

/// The recorded form of a value of the settings or of a JSON body.
fn golden(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(flag) => (*flag).into(),
        Value::Int(number) => Golden::Int(number.as_i64().unwrap()),
        Value::Float(number) => (*number).into(),
        Value::List(items) => Golden::List(items.iter().map(golden).collect()),
        Value::Dict(items) => Golden::map(items.iter().map(|(k, v)| (k.str(), golden(v)))),
        text => text.as_str_like().expect("a plain value").into(),
    }
}

/// A recorded argument as a value.
fn value(data: &Golden) -> Value {
    match data {
        Golden::Null => Value::None,
        Golden::Bool(flag) => (*flag).into(),
        Golden::Int(number) => (*number).into(),
        Golden::Float(number) => (*number).into(),
        Golden::Str(text) => text.as_str().into(),
        Golden::List(items) => Value::List(items.iter().map(value).collect()),
        Golden::Map(items) => {
            let items = items.iter().map(|(key, item)| (key.clone(), value(item)));
            Value::Dict(Dict::from_str_pairs(items.collect()))
        }
        other => panic!("not a JSON argument: {}", other.describe()),
    }
}

/// Answers from the fixtures of a step and keeps the requests.
#[derive(Default)]
struct Wire {
    fixtures: Mutex<Map>,
    requests: Shared<Vec<Golden>>,
}

/// What `requests` raises, with the causes of urllib3 as texts, and without the URL as
/// `eos_requests::Error::told` has it.
fn failure(kind: &str) -> Error {
    let caused = |class, reason: &str| {
        Error::new(
            class,
            format!(
                "HTTPConnectionPool(host='ha.test', port=8123): Max retries exceeded \
                 (Caused by {reason})"
            ),
        )
    };
    match kind {
        "refused" => caused(
            Class::ConnectionError,
            "NewConnectionError(\"HTTPConnection(host='ha.test', port=8123): Failed to establish \
             a new connection: [Errno 111] Connection refused\")",
        ),
        "unknown host" => caused(
            Class::ConnectionError,
            "NameResolutionError(\"HTTPConnection(host='ha.test', port=8123): Failed to resolve \
             'ha.test' ([Errno -2] Name or service not known)\")",
        ),
        "connect timeout" => caused(
            Class::ConnectTimeout,
            "ConnectTimeoutError(<HTTPConnection(host='ha.test', port=8123)>, 'Connection to \
             ha.test timed out.')",
        ),
        "read timeout" => Error::new(Class::ReadTimeout, "Read timed out. (read timeout=10)"),
        "aborted" => Error::new(
            Class::ConnectionError,
            "('Connection aborted.', RemoteDisconnected('Remote end closed connection without \
             response'))",
        ),
        other => panic!("unknown failure {other}"),
    }
}

impl Transport for Wire {
    fn send(
        &self,
        _: &mut Pools,
        request: &PreparedRequest,
        timeout: &Timeout,
    ) -> eos_requests::Result<Reply> {
        let body = request.body.as_deref().filter(|body| !body.is_empty());
        let body = body.map_or(Golden::Null, |body| {
            golden(&loads(std::str::from_utf8(body).unwrap()).unwrap())
        });
        let header = |name: &str| match request.headers.get(name) {
            Some(value) => Golden::from(value),
            None => Golden::Null,
        };
        let seconds = [5, 10, 30]
            .into_iter()
            .find(|s| *timeout == Timeout::both(Seconds::Int(*s)));
        self.requests.lock().unwrap().push(Golden::List(vec![
            request.method.as_str().into(),
            request.url.as_str().into(),
            Golden::map(["Authorization", "Content-Type"].map(|name| (name, header(name)))),
            body,
            Golden::Int(seconds.expect("a known timeout")),
        ]));
        let name = format!("{} {}", request.method, request.url);
        match self.fixtures.lock().unwrap().get(&name) {
            None => Err(Error::new(
                Class::ConnectionError,
                format!(
                    "no fixture for {} {}",
                    request.method,
                    eos_log::address(&request.url)
                ),
            )),
            Some(Golden::Str(kind)) => Err(failure(kind)),
            Some(answer) => {
                let answer = answer.as_list().unwrap();
                Ok(Reply {
                    status: u16::try_from(answer[0].as_i64().unwrap()).unwrap(),
                    reason: if answer[0].as_i64().unwrap() >= 400 {
                        "Error"
                    } else {
                        "OK"
                    }
                    .into(),
                    headers: Default::default(),
                    body: Body::content(answer[1].as_str().unwrap().as_bytes().to_vec()),
                })
            }
        }
    }
}

/// One connection of [`Broker`], which connects nowhere.
struct Line {
    greeting: Message,
    listener: Listener,
    waiting: Vec<(String, Delivery)>,
}

#[derive(Default)]
struct Broker {
    seconds: AtomicU64,
    actions: Shared<Vec<Golden>>,
    line: Shared<Option<Line>>,
}

struct Open {
    farewell: Message,
    actions: Shared<Vec<Golden>>,
    line: Shared<Option<Line>>,
}

fn action(message: &Message) -> Golden {
    Golden::List(vec![
        "publish".into(),
        message.topic.as_str().into(),
        message.payload.as_str().into(),
        Golden::Int(1),
        true.into(),
    ])
}

impl Connection for Open {
    fn publish(&self, message: Message) -> Result<Delivery, PublishError> {
        if message.topic.contains(['+', '#']) {
            return Err(PublishError("Publish topic cannot contain wildcards."));
        }
        self.actions.lock().unwrap().push(action(&message));
        let delivery = Delivery::default();
        if let Some(line) = &mut *self.line.lock().unwrap() {
            line.waiting.push((message.topic, delivery.clone()));
        }
        Ok(delivery)
    }

    fn stop(&mut self) {
        let mut actions = self.actions.lock().unwrap();
        actions.extend([action(&self.farewell), texts(&["stop"])]);
    }
}

impl Connect for Broker {
    fn connect(
        &self,
        options: Options,
        listener: Listener,
    ) -> std::io::Result<Box<dyn Connection>> {
        let (username, password) = options.login.map_or((Golden::Null, Golden::Null), |login| {
            (login.0.into(), login.1.map_or(Golden::Null, Into::into))
        });
        let Golden::List(will) = action(&options.farewell) else {
            unreachable!()
        };
        self.actions.lock().unwrap().push(Golden::List(vec![
            "connect".into(),
            Golden::map([
                ("username", username),
                ("password", password),
                ("will", Golden::List(will[1..].to_vec())),
                // `eos_mqtt::Timing`, tested there.
                ("delays", Golden::list([Golden::Int(1), Golden::Int(30)])),
                ("host", options.host.into()),
                ("port", Golden::Int(options.port.into())),
            ]),
        ]));
        *self.line.lock().unwrap() = Some(Line {
            greeting: options.greeting,
            listener,
            waiting: vec![],
        });
        Ok(Box::new(Open {
            farewell: options.farewell,
            actions: self.actions.clone(),
            line: self.line.clone(),
        }))
    }

    fn monotonic(&self) -> Duration {
        Duration::from_secs(self.seconds.load(Relaxed))
    }
}

impl Broker {
    /// Tell the publisher what happened to the connection.
    fn event(&self, event: &[Golden]) {
        let mut line = self.line.lock().unwrap();
        let line = line.as_mut().expect("a connection");
        match event[0].as_str().unwrap() {
            "connected" => {
                (line.listener)(Event::Connected);
                self.actions.lock().unwrap().push(action(&line.greeting));
            }
            "refused" => {
                let code = u8::try_from(event[1].as_i64().unwrap()).unwrap();
                (line.listener)(Event::Refused(eos_mqtt::packet::refusal(code)));
            }
            "lost" => (line.listener)(Event::Disconnected("Unspecified error")),
            "unreachable" => (line.listener)(Event::Unreachable),
            "ack" => line.waiting.retain(|(topic, delivery)| {
                let confirmed = event.get(1).is_none_or(|topics| {
                    let mut topics = topics.as_list().unwrap().iter();
                    topics.any(|known| known.as_str().unwrap() == topic)
                });
                if confirmed {
                    delivery.confirm();
                }
                !confirmed
            }),
            other => panic!("unknown event {other}"),
        }
    }
}

fn settings(
    world: &World,
    adapter: &Adapter,
    wire: Arc<Wire>,
    token: Option<&str>,
    init: &Golden,
) -> ConfigEos {
    let env = ["EOS_DIR", "EOS_CONFIG_DIR"].map(|name| (name.to_owned(), world.text.clone()));
    let inputs = world.inputs(env.into(), Dict::new());
    let mut sections = Sections::live(&inputs);
    sections.providers.adapter_provider_ids = Arc::new(ProviderIds);
    sections.providers.homeassistant = adapter.runtime(wire);
    let mut runtime = Runtime::system();
    runtime.environment = Arc::new(FixedEnvironment(
        token
            .map(|token| ("SUPERVISOR_TOKEN".into(), token.into()))
            .into_iter()
            .collect(),
    ));
    runtime.ems = Some(adapter.ems_runtime());
    let Value::Dict(init) = value(init) else {
        panic!("expected dictionary")
    };
    let clock = Arc::new(support::FixedClock {
        temporary: format!("{}/temporary", world.text),
    });
    ConfigEos::new(inputs, sections, clock, runtime, &init).unwrap()
}

/// `pv_charge_limit_w` of an instruction is put into the parsed model: the package of the
/// energy management plan adds the field.
fn plan(data: &Golden) -> Value {
    let text = dumps(&value(data), &DumpsOptions::default()).unwrap();
    let mut plan = model_validate_json(energy_management_plan(), &text, None).unwrap();
    let Value::Model(model) = &mut plan else {
        panic!("expected a model")
    };
    let Some(Value::List(mut instructions)) = model.get("instructions").cloned() else {
        panic!("expected instructions")
    };
    for (item, data) in instructions
        .iter_mut()
        .zip(data.get("instructions").unwrap().as_list().unwrap())
    {
        if let (Value::Model(item), Ok(limit)) = (item, data.get("pv_charge_limit_w")) {
            item.set_dict("pv_charge_limit_w", value(limit));
        }
    }
    model.set_dict("instructions", Value::List(instructions));
    plan
}

fn solution(data: &Golden) -> OptimizationSolution {
    let zone = TzArg::Name(data.get("zone").unwrap().as_str().unwrap().to_owned());
    let index = data.get("index").unwrap().as_list().unwrap();
    let index: Vec<_> = index
        .iter()
        .map(|us| {
            datetime_utc(us.as_i64().unwrap())
                .unwrap()
                .in_timezone(&zone)
                .unwrap()
        })
        .collect();
    let number = |value: &Golden| match value {
        Golden::Str(text) => text.parse().unwrap(),
        value => value.as_f64().unwrap(),
    };
    let columns = data.get("columns").unwrap().as_map().unwrap();
    let columns = columns.iter().map(|(name, values)| {
        let values = values.as_list().unwrap();
        let column = if values.iter().any(Golden::is_null) {
            let optional = |v: &Golden| (!v.is_null()).then(|| number(v));
            Column::Optional(values.iter().map(optional).collect())
        } else {
            Column::Floats(values.iter().map(number).collect())
        };
        (name.clone(), column)
    });
    let frame = Frame {
        columns: columns.collect(),
        index,
    };
    let until = data.get("valid_until").unwrap();
    OptimizationSolution {
        id: "solution".into(),
        generated_at: frame.index[0].clone(),
        comment: None,
        valid_from: None,
        valid_until: (!until.is_null()).then(|| datetime_utc(until.as_i64().unwrap()).unwrap()),
        total_losses_energy_wh: 0.0,
        total_revenues_amt: 0.0,
        total_costs_amt: 0.0,
        fitness_score: vec![],
        prediction: frame.clone(),
        solution: frame,
    }
}

fn run(name: &str, scenario: &Golden) -> Golden {
    let world = World::new("stages");
    let wire = Arc::new(Wire::default());
    let broker = Arc::new(Broker::default());
    broker.seconds.store(1000, Relaxed);
    let connection: Shared<Vec<Golden>> = Arc::default();
    let log: Log = {
        let connection = connection.clone();
        Arc::new(move |severity, text: &str| {
            let level = match severity {
                Severity::Info => "INFO",
                Severity::Warning => "WARNING",
                Severity::Error => "ERROR",
            };
            connection.lock().unwrap().push(texts(&[level, text]));
        })
    };
    let token = scenario.get("token").unwrap();
    let token = (!token.is_null()).then(|| token.as_str().unwrap().to_owned());
    let mut adapter = Adapter::new(token.clone(), broker.clone(), log);
    let data = scenario.get("settings").unwrap();
    let mut config = settings(&world, &adapter, wire.clone(), token.as_deref(), data);
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let names = |key| match scenario.get(key) {
        Ok(names) => names.as_list().unwrap().to_vec(),
        Err(_) => vec![],
    };
    let mut outcomes = vec![];
    for step in scenario.get("steps").unwrap().as_list().unwrap() {
        let now = step.get("now").unwrap().as_i64().unwrap();
        if let Ok(seconds) = step.get("monotonic") {
            let seconds = seconds.as_f64().unwrap() as u64;
            broker.seconds.store(seconds, Relaxed);
        }
        let fixtures = step.get("fixtures").map(|f| f.as_map().unwrap().clone());
        *wire.fixtures.lock().unwrap() = fixtures.unwrap_or_default();
        if let Ok(changes) = step.get("change") {
            for (path, new) in changes.as_map().unwrap().iter() {
                config.set_nested_value(path, &value(new)).unwrap();
            }
        }
        // Reading the settings can list the entities of Home Assistant.
        take(&wire.requests);
        if let Ok(events) = step.get("events") {
            for event in events.as_list().unwrap() {
                broker.event(event.as_list().unwrap());
            }
        }
        let force = step
            .get("force")
            .is_ok_and(|force| force.as_bool().unwrap());
        let observation = datetime_utc(now).unwrap();
        let present = |key| step.get(key).ok().filter(|value| !value.is_null());
        let solution = present("solution").map(solution);
        let plan = present("plan").map_or(Value::None, plan);
        let stage = match step.get("stage").unwrap().as_str().unwrap() {
            "DATA_ACQUISITION" => Stage::DataAcquisition {
                observation: &observation,
            },
            _ => Stage::ControlDispatch {
                plan: &plan,
                solution: solution.as_ref(),
            },
        };
        let mut context = Context::default();
        context.clock = Clock::Frozen(now);
        let outcome = with_context(context, || {
            adapter.update_data(&mut config, &mut measurement, wire.as_ref(), stage, force)
        });
        let outcome = outcome.map_or_else(
            |error| texts(&[&error.class, &error.message]),
            |()| Golden::Null,
        );
        let requests = take(&wire.requests);
        let mut logged: Vec<Golden> = vec![];
        for note in adapter.diagnostics() {
            let level = if note.kind.is_error() {
                "ERROR"
            } else {
                "WARNING"
            };
            logged.push(texts(&[level, &note.message]));
        }
        logged.dedup();
        let readings = measurement.sequence.collect_records().unwrap();
        let readings = readings.iter().map(|record| {
            let us = instant_us(record.date_time().unwrap()).unwrap();
            let values = names("readings").into_iter().filter_map(|key| {
                let value = golden(record.configured_value(key.as_str().unwrap())?);
                (!value.is_null()).then(|| (key.as_str().unwrap().to_owned(), value))
            });
            Golden::List(vec![Golden::Int(us), Golden::map(values)])
        });
        let readings = Golden::List(readings.collect());
        let updated = ["HomeAssistant", "NodeRED", "MQTT"]
            .into_iter()
            .filter(|id| {
                let provider = adapter.provider_by_id(id).unwrap();
                provider
                    .update_datetime()
                    .is_some_and(|date| instant_us(date).unwrap() == now)
            });
        let watched = names("watched").into_iter().map(|path| {
            let path = path.as_str().unwrap();
            let value = config.get_nested_value(path).map_or_else(
                |error| Golden::map([("raises", eos_adapter::Error::from_model(error).class)]),
                |value| golden(&value),
            );
            (path.to_owned(), value)
        });
        outcomes.push(Golden::map([
            ("outcome", outcome),
            ("requests", requests),
            ("mqtt", take(&broker.actions)),
            ("logged", Golden::List(logged)),
            ("connection", take(&connection)),
            ("readings", readings),
            ("updated", Golden::list(updated)),
            ("watched", Golden::map(watched)),
        ]));
    }
    assert!(!outcomes.is_empty(), "{name}");
    Golden::List(outcomes)
}

#[test]
fn recorded_scenarios() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    // The port does not quote the state of an entity.
    let own = [(
        "State 'playing' of entity 'sensor.playing' is not a number.",
        Some("State of entity 'sensor.playing' is not a number (str of size 7)."),
    )];
    for call in &Case::load("adapterstages/run")?.own_messages(&own)?.calls {
        report.add(call.compare_result(run(&call.label, call.arg("scenario")?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn recorded_functions() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("adapterstages/convert_to_expected_unit")?.calls {
        let unit = call.arg("unit")?;
        let outcome = convert_to_expected_unit(
            call.arg("value")?.as_f64()?,
            (!unit.is_null()).then(|| unit.as_str().unwrap()),
            call.arg("expected_unit")?.as_str()?,
        )
        .map_err(|error| eos_parity::Exception::new("ValueError", error.message));
        report.add(call.compare_outcome(outcome));
    }
    for call in &Case::load("adapterstages/expected_unit")?.calls {
        let unit = expected_unit(call.arg("key")?.as_str()?);
        report.add(call.compare_result(unit.map_or(Golden::Null, Golden::from)));
    }
    for call in &Case::load("adapterstages/node_id")?.calls {
        let node = discovery_node_id(call.arg("base_topic")?.as_str()?);
        report.add(call.compare_result(node));
    }
    report.finish();
    Ok(())
}
