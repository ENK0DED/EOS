//! Offline worker integration for the two EMS stages, including wire requests.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_adapter::{Adapter, CORE_API, HomeAssistant, ProviderIds, Stage, convert_entity_state};
use eos_commonsettings::runtime::{FixedEnvironment, Runtime};
use eos_config::{classes::Sections, config::ConfigEos};
use eos_coremodel::pyjson::loads;
use eos_data::{
    measurement::Measurement,
    timestamp::{datetime_utc, instant_us},
};
use eos_emplan::emplan::plan::energy_management_plan;
use eos_optimization::solution::{Column, Frame, OptimizationSolution};
use eos_parity::{Case, Report, Value as Golden};
use eos_providersettings::seams::AdapterProviderIds;
use eos_pydantic::{
    model::model_validate_json,
    value::{Dict, Value},
};
use eos_requests::{
    Fixture, FixtureAnswer, Fixtures, Pools, PreparedRequest, Reply, Seconds, Timeout, Transport,
};
use eos_time::context::{Clock, Context, with_context};
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};
use support::World;

const SLOT: i64 = 1_735_689_600_000_000; // 2025-01-01 UTC
const OBSERVATION: i64 = SLOT + 123_456_789;
const GET: &str = "http://127.0.0.1:1880/eos/data_aquisition";
const POST: &str = "http://127.0.0.1:1880/eos/control_dispatch";

fn at<T>(us: i64, run: impl FnOnce() -> T) -> T {
    let mut context = Context::default();
    context.clock = Clock::Frozen(us);
    with_context(context, run)
}

/// Without a broker.
fn new_adapter(token: Option<&str>) -> Adapter {
    let broker = Arc::new(eos_mqtt::Unreachable::default());
    Adapter::new(token.map(Into::into), broker, Arc::new(|_, _| {}))
}

fn messages(adapter: &Adapter) -> Vec<&str> {
    let notes = adapter.diagnostics().iter();
    notes.map(|note| note.message.as_str()).collect()
}

struct Wire {
    fixtures: Fixtures,
    calls: Mutex<Vec<(PreparedRequest, Timeout)>>,
}

impl Wire {
    fn new(fixtures: Vec<Fixture>) -> Self {
        Self {
            fixtures: Fixtures::new(fixtures),
            calls: Mutex::default(),
        }
    }

    fn take(&self) -> Vec<(PreparedRequest, Timeout)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl Transport for Wire {
    fn send(
        &self,
        pools: &mut Pools,
        request: &PreparedRequest,
        timeout: &Timeout,
    ) -> eos_requests::Result<Reply> {
        self.calls.lock().unwrap().push((request.clone(), *timeout));
        self.fixtures.send(pools, request, timeout)
    }
}

fn settings(world: &World, adapter: &Adapter, wire: Arc<Wire>, init: Json) -> ConfigEos {
    let env = vec![
        ("EOS_DIR".into(), world.text.clone()),
        ("EOS_CONFIG_DIR".into(), world.text.clone()),
    ];
    let inputs = world.inputs(env, Dict::new());
    let mut sections = Sections::live(&inputs);
    sections.providers.adapter_provider_ids = Arc::new(ProviderIds);
    sections.providers.homeassistant = adapter.runtime(wire);
    let mut runtime = Runtime::system();
    runtime.environment = Arc::new(FixedEnvironment::default());
    runtime.ems = Some(adapter.ems_runtime());
    let Value::Dict(init) = loads(&init.to_string()).unwrap() else {
        panic!("expected dictionary")
    };
    ConfigEos::new(
        inputs,
        sections,
        Arc::new(support::FixedClock {
            temporary: format!("{}/temporary", world.text),
        }),
        runtime,
        &init,
    )
    .unwrap()
}

fn state(entity: &str, value: &str) -> Fixture {
    Fixture::reply(
        "GET",
        &format!("{CORE_API}/states/{entity}"),
        200,
        json!({"state": value}).to_string().as_bytes(),
    )
}

fn list(value: Value) -> Vec<String> {
    let Value::List(items) = value else {
        panic!("expected list")
    };
    items.iter().map(Value::str).collect()
}

fn body(request: &PreparedRequest) -> Json {
    serde_json::from_slice(request.body.as_deref().unwrap()).unwrap()
}

#[test]
fn recorded_configuration_fields() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("providersettings/adapter_provider_ids")?.calls {
        report.add(
            call.compare_result(Golden::List(
                ProviderIds
                    .adapter_provider_ids()
                    .into_iter()
                    .map(Golden::from)
                    .collect(),
            )),
        );
    }
    for call in &Case::load("providersettings/initialized_homeassistant")?.calls {
        let scenario = call.arg("scenario")?.as_str()?;
        if scenario == "wrong provider" {
            call.skip("Python replaces provider_by_id with a non-adapter. Rust has a closed provider registry.");
            continue;
        }
        let world = World::new("adapter");
        let wire = Arc::new(Wire::new(vec![Fixture::reply(
            "GET",
            &format!("{CORE_API}/states"),
            200,
            br#"[{"entity_id":"sensor.pv"},{"entity_id":"sensor.eos_x"},{"entity_id":"a.b"}]"#,
        )]));
        let mut adapter = new_adapter((scenario == "runtime").then_some("stand-in"));
        let config = settings(&world, &adapter, wire.clone(), json!({}));
        if scenario == "runtime" {
            adapter.set_publication(
                Some(vec!["test_b".into(), "test_a".into()]),
                vec!["battery1".into(), "abc".into()],
            );
        }
        let fields = [
            "homeassistant_entity_ids",
            "eos_solution_entity_ids",
            "eos_device_instruction_entity_ids",
        ];
        let result = Golden::map(fields.map(|name| {
            let ids = list(
                config
                    .get_nested_value(&format!("adapter/homeassistant/{name}"))
                    .unwrap(),
            );
            let mut answer = vec![Golden::from("list")];
            answer.extend(ids.into_iter().map(Golden::from));
            (name, Golden::map([("ok", Golden::List(answer))]))
        }));
        report.add(call.compare_result(result));
        assert_eq!(wire.take().len(), usize::from(scenario == "runtime"));
    }
    report.finish();
    Ok(())
}

#[test]
fn acquisition_registers_meters_and_keeps_real_device_times() {
    let world = World::new("acquisition");
    let wire = Arc::new(Wire::new(vec![
        state("sensor.soc", "0.75"),
        state("sensor.capacity", "12000"),
        state("sensor.zero", "0"),
        state("sensor.missing", "unavailable"),
        state("sensor.load", " 12.5 "),
        state("sensor.export", "0"),
        state("sensor.import", "13.2"),
        state("sensor.pv", "1.25"),
        state("sensor.bad", "on"),
        Fixture::reply("GET", GET, 200, b"{}"),
    ]));
    let mut adapter = new_adapter(Some("stand-in"));
    let mut config = settings(
        &world,
        &adapter,
        wire.clone(),
        json!({
            "devices": {"batteries": {"battery1": {"device_id":"battery1",
                "profile_adjustment": {"nominal_capacity_wh": 8000}, "min_soc_percentage": 10}}},
            "measurement": {"load_emr_keys":["existing"]},
            "adapter": {"provider":["NodeRED","HomeAssistant"], "homeassistant":{
                "config_entity_ids": {
                    "devices/batteries/battery1/profile_adjustment/nominal_capacity_wh":"sensor.capacity",
                    "devices/batteries/battery2/profile_adjustment/nominal_capacity_wh":"sensor.capacity",
                    "devices/batteries/battery1/min_soc_percentage":"sensor.zero",
                    "general/latitude":"sensor.missing"
                },
                "device_measurement_entity_ids":{"battery1_soc_factor":"sensor.soc"},
                "load_emr_entity_ids":["sensor.bad","sensor.missing","sensor.load","sensor.load"],
                "grid_export_emr_entity_ids":["sensor.export"],
                "grid_import_emr_entity_ids":["sensor.import"],
                "pv_production_emr_entity_ids":["sensor.pv"]
            }}
        }),
    );
    assert_eq!(
        adapter
            .enabled_providers(&config)
            .iter()
            .map(|p| p.provider_id())
            .collect::<Vec<_>>(),
        ["HomeAssistant", "NodeRED"]
    );
    let mut m = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let start = datetime_utc(SLOT).unwrap();
    let observation = datetime_utc(OBSERVATION).unwrap();
    let old = datetime_utc(SLOT - 1_000_000).unwrap();
    m.sequence
        .update_value(&old, vec![("existing".into(), 1.0.into())])
        .unwrap();
    m.report_conversion_failure("test", "failed");
    let stage = Stage::DataAcquisition {
        observation: &observation,
    };
    for pass in 0..2 {
        at(OBSERVATION, || {
            adapter.update_data(&mut config, &mut m, wire.as_ref(), stage, false)
        })
        .unwrap();
        assert_eq!(adapter.meter_keys_changed(), pass == 0);
        let log = messages(&adapter).join("\n");
        assert_eq!(
            log.contains("Legacy device measurement key"),
            pass == 0,
            "{log}"
        );
        assert!(
            log.contains("battery2") && log.contains("not a number"),
            "{log}"
        );
        let calls = wire.take();
        let (last, timeout) = calls.last().unwrap();
        assert_eq!(
            (last.method.as_str(), last.url.as_str(), body(last)),
            ("GET", GET, json!({}))
        );
        assert_eq!(*timeout, Timeout::both(Seconds::Int(5)));
        assert_eq!(
            calls[0].0.headers.get("Authorization"),
            Some("Bearer stand-in")
        );
        assert_eq!(calls[0].1, Timeout::both(Seconds::Int(10)));
        for provider in adapter.enabled_providers(&config) {
            assert_eq!(
                instant_us(provider.update_datetime().unwrap()).unwrap(),
                OBSERVATION
            );
        }
    }
    assert!(wire.fixtures.unanswered().is_empty());
    assert!(!m.report_conversion_failure("test", "failed"));
    assert!(matches!(
        m.sequence
            .get_by_datetime(&old, None)
            .unwrap()
            .unwrap()
            .configured_value("existing"),
        Some(Value::Float(1.0))
    ));
    assert!(m.sequence.get_by_datetime(&start, None).unwrap().is_none());
    let device = m
        .sequence
        .get_by_datetime(&observation, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        instant_us(device.date_time().unwrap()).unwrap(),
        OBSERVATION
    );
    assert!(matches!(
        device.configured_value("battery1-soc-factor"),
        Some(Value::Float(0.75))
    ));
    for (id, value) in [
        ("sensor.load", 12.5),
        ("sensor.export", 0.0),
        ("sensor.import", 13.2),
        ("sensor.pv", 1.25),
    ] {
        assert!(matches!(device.configured_value(id),Some(Value::Float(f)) if *f == value));
    }
    assert!(device.configured_value("sensor.bad").is_none());
    assert!(device.configured_value("sensor.missing").is_none());
    assert!(m.measurement_channel("sensor.missing").is_ok());
    assert_eq!(
        list(
            config
                .get_nested_value("measurement/load_emr_keys")
                .unwrap()
        ),
        [
            "existing",
            "sensor.bad",
            "sensor.missing",
            "sensor.load",
            "sensor.load"
        ]
    );
    let get = |path| {
        config
            .get_nested_value(path)
            .unwrap()
            .str()
            .parse::<f64>()
            .unwrap()
    };
    assert_eq!(get("devices/batteries/battery1/min_soc_percentage"), 0.0);
    assert_eq!(
        get("devices/batteries/battery1/profile_adjustment/nominal_capacity_wh"),
        12000.0
    );
    assert!(
        config
            .get_nested_value("devices/batteries/battery2/device_id")
            .is_err()
    );
}

fn plan() -> Value {
    model_validate_json(energy_management_plan(), r#"{
        "id":"plan","generated_at":"2025-01-01T00:00:00Z","valid_until":"2025-01-01T01:00:00Z",
        "instructions":[
            {"id":"bat@slot@0","type":"FRBCInstruction","execution_time":"2024-12-31T23:59:59Z","actuator_id":"a","operation_mode_id":"OLD","operation_mode_factor":0.0},
            {"id":"bat@slot@1","type":"FRBCInstruction","execution_time":"2025-01-01T00:00:00Z","actuator_id":"a","operation_mode_id":"CHARGE","operation_mode_factor":0.8,"peak_shaving_threshold_w":0.0},
            {"id":"pump@1","type":"DDBCInstruction","execution_time":"2025-01-01T00:00:00Z","actuator_id":"b","operation_mode_id":"HEAT","operation_mode_factor":0.25},
            {"id":"other@1","type":"OMBCInstruction","execution_time":"2025-01-01T00:00:00Z","operation_mode_id":"UNKNOWN","operation_mode_factor":0.25},
            {"id":"future@1","type":"DDBCInstruction","execution_time":"2025-01-01T00:45:00Z","actuator_id":"b","operation_mode_id":"FUTURE","operation_mode_factor":1.0}
        ]
    }"#,None).unwrap()
}

fn solution() -> OptimizationSolution {
    let start = datetime_utc(SLOT).unwrap();
    let frame = Frame {
        index: vec![
            datetime_utc(SLOT - 900_000_000).unwrap(),
            start.clone(),
            datetime_utc(SLOT + 900_000_000).unwrap(),
        ],
        columns: vec![
            ("power".into(), Column::Floats(vec![0.0, 12.5, 15.0])),
            (
                "optional".into(),
                Column::Optional(vec![Some(1.0), None, Some(3.0)]),
            ),
        ],
    };
    OptimizationSolution {
        id: "solution".into(),
        generated_at: start.clone(),
        comment: None,
        valid_from: Some(start),
        valid_until: Some(datetime_utc(SLOT + 1_800_000_000).unwrap()),
        total_losses_energy_wh: 0.,
        total_revenues_amt: 0.,
        total_costs_amt: 0.,
        fitness_score: vec![],
        prediction: frame.clone(),
        solution: frame,
    }
}

#[test]
fn dispatch_uses_the_active_row_and_instruction_per_resource() {
    let world = World::new("dispatch");
    let mut fixtures = vec![Fixture::reply("POST", POST, 204, b"")];
    for (key, status) in [
        ("power", 201),
        ("optional", 200),
        ("bat@slot", 204),
        ("pump", 200),
    ] {
        fixtures.push(Fixture::reply(
            "POST",
            &format!("{CORE_API}/states/sensor.eos_{key}"),
            status,
            b"response",
        ));
    }
    let wire = Arc::new(Wire::new(fixtures));
    let mut adapter = new_adapter(Some("stand-in"));
    let mut config = settings(
        &world,
        &adapter,
        wire.clone(),
        json!({
            "adapter":{"provider":["HomeAssistant","NodeRED"],"homeassistant":{
                "solution_entity_ids":["sensor.eos_missing","sensor.eos_power","sensor.eos_optional"],
                "device_instruction_entity_ids":["sensor.eos_bat@slot","sensor.eos_pump","sensor.eos_other"]
            }}
        }),
    );
    let mut m = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let plan = plan();
    let solution = solution();
    let stage = Stage::ControlDispatch {
        plan: &plan,
        solution: Some(&solution),
    };
    at(SLOT, || {
        adapter.update_data(&mut config, &mut m, wire.as_ref(), stage, false)
    })
    .unwrap();
    let calls = wire.take();
    assert_eq!(calls.len(), 6);
    let bodies: Vec<_> = calls[..3].iter().map(|call| body(&call.0)).collect();
    assert_eq!(
        bodies,
        [json!("unknown"), json!(12.5), json!("unknown")]
            .map(|s| json!({"state":s,"attributes":{}}))
    );
    assert_eq!(
        body(&calls[3].0),
        json!({"state":"charge","attributes":{"operation_mode_factor":0.8,"peak_shaving_threshold_w":0.0}})
    );
    assert_eq!(
        body(&calls[4].0),
        json!({"state":"heat","attributes":{"operation_mode_factor":0.25}})
    );
    assert_eq!(
        body(&calls[5].0),
        json!({
            "bat@slot_op_mode":"CHARGE","bat@slot_op_factor":0.8,
            "bat@slot_peak_shaving_threshold_w":0.0,
            "pump_op_mode":"HEAT","pump_op_factor":0.25,"other_op_mode":"<unknown>","other_op_factor":0.0
        })
    );
    assert_eq!(
        messages(&adapter),
        [
            "The solution has no value 'missing' for the entity 'sensor.eos_missing', which is \
             set to unknown. Check the name in adapter.homeassistant.solution_entity_ids, unless \
             the value exists only at times, e.g. a PV charge limit.",
            "EOS parity: no network and no fixture for POST \
             http://supervisor/core/api/states/sensor.eos_missing",
            "Failed to update sensor.eos_bat@slot: response"
        ]
    );
    assert_eq!(
        list(config.get_nested_value("optimization/keys").unwrap()),
        ["date_time", "optional", "power"]
    );
    assert_eq!(
        list(
            config
                .get_nested_value("adapter/homeassistant/eos_device_instruction_entity_ids")
                .unwrap()
        ),
        [
            "sensor.eos_bat@slot",
            "sensor.eos_future",
            "sensor.eos_other",
            "sensor.eos_pump"
        ]
    );
    assert_eq!(
        list(
            config
                .get_nested_value("adapter/homeassistant/eos_solution_entity_ids")
                .unwrap()
        ),
        [
            "sensor.eos_date_time",
            "sensor.eos_optional",
            "sensor.eos_power"
        ]
    );
    at(SLOT + 1_800_000_000, || {
        adapter.dispatch(&config, wire.as_ref(), &plan, Some(&solution), false)
    })
    .unwrap();
    assert_eq!(wire.take().len(), 3);
    for now in [SLOT + 3_600_000_000, SLOT - 1_000_000_000] {
        at(now, || {
            adapter.dispatch(&config, wire.as_ref(), &plan, Some(&solution), false)
        })
        .unwrap();
        let calls = wire.take();
        assert_eq!(calls.len(), 1);
        assert_eq!(body(&calls[0].0), json!({}));
    }
    let missing = format!("POST {CORE_API}/states/sensor.eos_missing");
    assert!(wire.fixtures.unanswered().iter().all(|url| *url == missing));
    assert!(
        adapter
            .enabled_providers(&config)
            .iter()
            .all(|provider| provider.update_datetime().is_none())
    );
}

#[test]
fn entity_conversion_and_reader_errors() {
    for s in [
        "on", "True", " YES ", "y", "open", "opening", "locked", "home", "detected", "active",
    ] {
        assert!(matches!(convert_entity_state(s), Value::Bool(true)));
    }
    for s in [
        "off", "FALSE", "no", "n", "closed", "closing", "unlocked", "not_home", "clear", "idle",
    ] {
        assert!(matches!(convert_entity_state(s), Value::Bool(false)));
    }
    for s in ["unavailable", "Unknown", " none "] {
        assert!(matches!(convert_entity_state(s), Value::None));
    }
    assert!(matches!(
        convert_entity_state(" 1_200.1 "),
        Value::Float(1200.1)
    ));
    assert_eq!(
        convert_entity_state(" Playing ").as_str_like(),
        Some(" Playing ")
    );
    let fixtures = Fixtures::new(vec![
        state("a", ""),
        state("b", "playing"),
        Fixture::reply("GET", &format!("{CORE_API}/states/c"), 404, b"missing"),
        Fixture::reply("GET", &format!("{CORE_API}/states/d"), 200, b"{}"),
        Fixture::reply("GET", &format!("{CORE_API}/states/e"), 200, b"{"),
    ]);
    let missing = HomeAssistant::new(&fixtures, None);
    assert_eq!(
        missing.get_entity_state("a").unwrap_err().class,
        "RuntimeError"
    );
    assert!(missing.get_homeassistant_entity_ids().is_err());
    assert!(missing.set_entity_state("a", true.into(), None).is_err());
    assert!(fixtures.outgoing().is_empty());
    let client = HomeAssistant::new(&fixtures, Some("stand-in"));
    // An answer without a charset, with a mark at its start.
    let mut refused = Fixture::reply("GET", &format!("{CORE_API}/states"), 401, b"\xef\xbb\xbf{}");
    if let FixtureAnswer::Reply { headers, .. } = &mut refused.answer {
        headers.clear();
    }
    let list = Fixtures::new(vec![refused]);
    let (error, logged) = eos_log::capture(eos_log::Level::Error, || {
        HomeAssistant::new(&list, Some("stand-in"))
            .get_homeassistant_entity_ids()
            .unwrap_err()
    });
    assert_eq!(error.message, "Failed to read entity states: {}");
    assert_eq!(error.class, "ValueError");
    assert_eq!(logged[0].message, error.message);
    assert_eq!(client.read_measurement_value("a", None).unwrap(), None);
    assert_eq!(
        client
            .read_measurement_value("b", None)
            .unwrap_err()
            .message,
        "State 'playing' of entity 'b' is not a number."
    );
    assert_eq!(
        client.get_entity_state("c").unwrap_err().message,
        "Failed to read c: missing"
    );
    assert_eq!(client.get_entity_state("d").unwrap_err().class, "KeyError");
    assert_eq!(
        client.get_entity_state("e").unwrap_err().class,
        "JSONDecodeError"
    );
}

#[test]
fn node_failures_do_not_advance_the_timestamp_or_undo_acquisition() {
    let world = World::new("failures");
    let mut adapter = new_adapter(None);
    let ok = Arc::new(Wire::new(vec![Fixture::reply("GET", GET, 200, b"null")]));
    let mut config = settings(
        &world,
        &adapter,
        ok.clone(),
        json!({
            "adapter":{"homeassistant":{"load_emr_entity_ids":["sensor.offline"]}}
        }),
    );
    assert_eq!(
        adapter.provider_by_id("bad").err().unwrap().message,
        "Unknown provider id: 'bad' of 'dict_keys(['HomeAssistant', 'NodeRED', 'MQTT'])'."
    );
    let mut m = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let start = datetime_utc(SLOT).unwrap();
    let stage = Stage::DataAcquisition {
        observation: &start,
    };
    adapter
        .update_data(&mut config, &mut m, ok.as_ref(), stage, false)
        .unwrap();
    assert!(ok.take().is_empty());
    assert!(adapter.enabled_providers(&config).is_empty());
    at(SLOT, || {
        adapter.update_data(&mut config, &mut m, ok.as_ref(), stage, true)
    })
    .unwrap();
    assert_eq!(ok.take().len(), 1);
    assert_eq!(
        messages(&adapter),
        [
            "No Home Assistant access token available. Set 'adapter.homeassistant.token' (and \
             'base_url') when EOS is not running as a Home Assistant add-on."
        ]
    );
    let failure = |detail: String| {
        format!("NodeRED `data_aquisition` fails at `http://127.0.0.1:1880`: {detail}")
    };
    let no_detail = |body| failure(format!("No error details for data '{{}}' '{body}'"));
    for (status, body, text) in [
        (
            403,
            r#"{"detail":"not allowed"}"#,
            failure("not allowed".into()),
        ),
        (500, "upstream", no_detail("upstream")),
        (500, "{}", no_detail("{}")),
        (400, "[]", "'list' object has no attribute 'get'".into()),
    ] {
        let wire = Fixtures::new(vec![Fixture::reply("GET", GET, status, body.as_bytes())]);
        let (error, logged) = eos_log::capture(eos_log::Level::Info, || {
            at(OBSERVATION, || {
                adapter.update_data(&mut config, &mut m, &wire, stage, true)
            })
            .unwrap_err()
        });
        assert_eq!(error.class, "RuntimeError");
        let logged: Vec<_> = logged.iter().map(|entry| entry.message.as_str()).collect();
        let sent = "NodeRED data_aquisition at http://127.0.0.1:1880: {}";
        // Python fails inside of its error handling at an answer that is a list.
        let lines = if status == 400 {
            vec![sent]
        } else {
            vec![sent, &text]
        };
        assert_eq!(logged, lines);
        assert_eq!(
            error.message,
            format!("Adapter NodeRED fails on update:\n{text}\n")
        );
        let updated = |id| {
            instant_us(
                adapter
                    .provider_by_id(id)
                    .unwrap()
                    .update_datetime()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(updated("HomeAssistant"), OBSERVATION);
        assert_eq!(updated("NodeRED"), SLOT);
    }
    let wire = Fixtures::default();
    let error = adapter
        .update_data(&mut config, &mut m, &wire, stage, true)
        .unwrap_err();
    assert_eq!(error.class, "RuntimeError");
    assert!(error.message.contains("no network and no fixture"));
    assert_eq!(wire.unanswered(), [format!("GET {GET}")]);
    let failure = Fixtures::new(vec![Fixture::reply(
        "POST",
        POST,
        400,
        br#"{"detail":"dispatch failed"}"#,
    )]);
    let error = at(OBSERVATION, || {
        adapter.dispatch(&config, &failure, &plan(), Some(&solution()), true)
    })
    .unwrap_err();
    assert_eq!(
        error.message,
        "Adapter NodeRED fails on update:\nNodeRED `control_dispatch` fails at \
         `http://127.0.0.1:1880`: dispatch failed\n"
    );
    assert_eq!(
        list(config.get_nested_value("optimization/keys").unwrap()),
        ["date_time", "optional", "power"]
    );
}

#[test]
fn pv_reader_selects_only_the_token_for_the_requested_api() {
    let payload = br#"{"state":"12","attributes":{"forecast":[{"power":12.5}]}}"#;
    let wire = Wire::new(vec![
        Fixture::reply("GET", &format!("{CORE_API}/states/sensor.pv"), 200, payload),
        Fixture::reply("GET", "http://ha.test/api/states/sensor.pv", 200, payload),
        Fixture::reply("GET", "http://ha.test/api/states/unknown", 404, b"missing"),
    ]);
    let client = HomeAssistant::new(&wire, Some("addon"));
    assert!(
        client
            .pv_entity(Some("http://ha.test"), None, "sensor.pv")
            .is_err()
    );
    assert!(wire.take().is_empty());
    let via_addon = client.pv_entity(None, Some("other"), "sensor.pv").unwrap();
    let via_api = client
        .pv_entity(Some("http://ha.test///"), Some("other"), "sensor.pv")
        .unwrap();
    assert_eq!(via_api.repr(), via_addon.repr());
    assert_eq!(
        via_api.repr(),
        "{'state': '12', 'attributes': {'forecast': [{'power': 12.5}]}}"
    );
    let calls = wire.take();
    assert_eq!(
        calls[0].0.headers.get("Authorization"),
        Some("Bearer addon")
    );
    assert_eq!(
        calls[1].0.headers.get("Authorization"),
        Some("Bearer other")
    );
    assert!(calls.iter().all(
        |(r, t)| r.headers.get("Content-Type") == Some("application/json")
            && *t == Timeout::both(Seconds::Int(30))
    ));
    let error = client
        .pv_entity(Some("http://ha.test"), Some("other"), "unknown")
        .unwrap_err();
    assert_eq!(
        error.message,
        "Failed to fetch pvforecast entity 'unknown' from Home Assistant"
    );
    assert_eq!(error.class, "RuntimeError");
    assert!(wire.fixtures.unanswered().is_empty());
}

#[test]
fn configuration_handles_unreachable_or_invalid_entity_lists() {
    let adapter = new_adapter(Some("stand-in"));
    let url = format!("{CORE_API}/states");
    for (status, body) in [
        (500, b"error".as_slice()),
        (200, b"[{}]"),
        (200, b"invalid JSON"),
        (200, b"[[[[[[[[[[[[[[[[["),
    ] {
        let wire = Arc::new(Fixtures::new(vec![Fixture::reply(
            "GET", &url, status, body,
        )]));
        let client = HomeAssistant::new(wire.as_ref(), Some("stand-in"));
        assert!(client.get_homeassistant_entity_ids().is_err());
        assert!(
            adapter
                .runtime(wire.clone())
                .homeassistant_entity_ids(None, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(wire.outgoing().len(), 2);
    }
    let wire = Arc::new(Fixtures::default());
    let runtime = Runtime {
        documentation_mode: true,
        ..Runtime::system()
    };
    eos_commonsettings::runtime::scoped(runtime, || {
        assert!(
            adapter
                .runtime(wire.clone())
                .homeassistant_entity_ids(None, None)
                .unwrap()
                .is_empty()
        );
        assert!(wire.outgoing().is_empty());
    });
}

#[test]
fn discovery_ignores_nested_attributes_and_preserves_duplicate_entity_ids() {
    let states = json!([
        {"entity_id":"sensor.pv", "attributes":{"forecast":[{"power": 7.5}]}},
        {"entity_id":"sensor.eos_plan"},
        {"entity_id":"a.b"},
        {"entity_id":"a.b"}
    ]);
    let wire = Fixtures::new(vec![Fixture::reply(
        "GET",
        &format!("{CORE_API}/states"),
        200,
        states.to_string().as_bytes(),
    )]);
    let client = HomeAssistant::new(&wire, Some("stand-in"));
    assert_eq!(
        client.get_homeassistant_entity_ids().unwrap(),
        ["a.b", "a.b", "sensor.pv"]
    );
}

#[test]
fn excessive_setting_paths_are_rejected_before_io() {
    let world = World::new("paths");
    let mut adapter = new_adapter(Some("stand-in"));
    let wire = Arc::new(Wire::new(vec![]));
    let mut config = settings(
        &world,
        &adapter,
        wire.clone(),
        json!({
            "adapter":{"provider":["HomeAssistant"], "homeassistant":{
                "config_entity_ids":{("a/".repeat(65)):"sensor.state"}
            }}
        }),
    );
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let start = datetime_utc(SLOT).unwrap();
    let error = adapter
        .acquire(&mut config, &mut measurement, wire.as_ref(), &start, false)
        .unwrap_err();
    assert!(
        error.message.contains("setting path is too deep"),
        "{error}"
    );
    assert!(wire.take().is_empty());
}

#[path = "../../eos-loadfeed/tests/common/mod.rs"]
#[expect(dead_code, reason = "this replay has words of its own")]
mod feed;

#[test]
fn recorded_pv_forecasts_through_the_adapter_reader() {
    use eos_data::sequence::DataSequence;
    use eos_loadfeed::support::field;
    use eos_pvfeed::homeassistant::{HomeAssistantInputs, ID, update};

    let world = World::new("adapter-pv");
    let mut seams = Sections::live(&world.inputs(vec![], Dict::new())).providers;
    seams.prediction_provider_ids = Arc::new(feed::Ids(&[ID]));
    let classes = eos_providersettings::Classes::new(&seams);
    let class = classes.model("PVForecastCommonSettings").unwrap();
    feed::replay("pvfeed/homeassistant/update_data", |call| {
        let wire = feed::fixtures(call);
        let model = feed::settings(class, &feed::value(call.arg("settings").unwrap()));
        let settings = model.get("homeassistant").unwrap();
        let setup = call.arg("setup").unwrap();
        let zone = setup.get("timezone").unwrap().as_str().ok();
        let start = match setup.get("ems_start").unwrap() {
            Golden::Null => None,
            date => Some(feed::date(date)),
        };
        let mut seq = DataSequence::new(eos_pvfeed::record_class(false), ID);
        seq.settings.timezone = zone.map(str::to_owned);
        for before in call.arg("before").unwrap().as_list().unwrap() {
            let pair = before.as_list().unwrap();
            let columns = pair[1]
                .as_map()
                .unwrap()
                .iter()
                .map(|(key, value)| (key.clone(), feed::value(value)))
                .collect();
            seq.update_value(&feed::date(&pair[0]), columns).unwrap();
        }
        let supervisor = call
            .arg("environ")
            .unwrap()
            .get("SUPERVISOR_TOKEN")
            .ok()
            .and_then(|v| v.as_str().ok());
        let client = HomeAssistant::new(&wire, supervisor);
        let answer = feed::logged(eos_log::Level::Info, || {
            client
                .pv_entity(
                    field(settings, "base_url").as_str_like(),
                    field(settings, "token").as_str_like(),
                    field(settings, "entity_id").as_str_like().unwrap(),
                )
                .and_then(|state| {
                    update(
                        &mut seq,
                        &HomeAssistantInputs {
                            settings: &model,
                            zone,
                            hours: setup.get("hours").unwrap().as_i64().unwrap(),
                            start: start.as_ref(),
                            supervisor_token: None,
                            entity_state: Some(&state),
                        },
                        &wire,
                    )
                })
                .err()
        });
        feed::result(&mut seq, &wire, answer, None)
    });
}

#[test]
fn acquisition_reads_live_settings_between_providers() {
    use eos_ems::{EnergyManagement, Mode, RunOptions, Services};
    use eos_time::datetime::DateTime;
    struct Worker<'a> {
        adapter: &'a mut Adapter,
        wire: &'a Wire,
        forecast_seen: bool,
    }
    impl Services for Worker<'_> {
        fn adapter_mut(
            &mut self,
            config: &mut ConfigEos,
            stage: eos_ems::Stage,
            _: &DateTime,
            observation: &DateTime,
            measurement: &mut Measurement,
            _: Option<&eos_ems::Published>,
        ) -> eos_ems::Result<()> {
            assert_eq!(stage, eos_ems::Stage::DataAcquisition);
            assert_eq!(instant_us(observation).unwrap(), OBSERVATION);
            self.adapter
                .acquire(config, measurement, self.wire, observation, false)
                .map_err(|error| eos_ems::Error::of(&error))
        }

        fn update_prediction_with_config(
            &mut self,
            config: &ConfigEos,
            start: &DateTime,
            measurement: &mut Measurement,
            _: bool,
            _: bool,
        ) -> eos_ems::Result<()> {
            assert_eq!(instant_us(start).unwrap(), SLOT);
            assert_eq!(
                config
                    .get_nested_value("adapter/nodered/port")
                    .unwrap()
                    .str(),
                "2880"
            );
            let record = measurement
                .sequence
                .get_by_datetime(&datetime_utc(OBSERVATION).unwrap(), None)
                .unwrap()
                .unwrap();
            assert!(matches!(
                record.configured_value("sensor.load"),
                Some(Value::Float(25.0))
            ));
            self.forecast_seen = true;
            Ok(())
        }
    }
    let world = World::new("live-settings");
    let mut adapter = new_adapter(Some("stand-in"));
    let wire = Arc::new(Wire::new(vec![
        state("sensor.port", "2880"),
        state("sensor.invalid", "65535"),
        state("sensor.load", "25"),
        Fixture::reply(
            "GET",
            "http://127.0.0.1:2880/eos/data_aquisition",
            503,
            br#"{"detail":"flow unavailable"}"#,
        ),
    ]));
    let mut config = settings(
        &world,
        &adapter,
        wire.clone(),
        json!({
            "adapter":{"provider":["HomeAssistant","NodeRED"],"homeassistant":{
                "config_entity_ids":{"adapter/nodered/port":"sensor.port","server/port":"sensor.invalid"},
                "load_emr_entity_ids":["sensor.load"]
            }}
        }),
    );
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    config
        .set_nested_value(
            "measurement/load_emr_keys",
            &Value::List(vec!["sensor.load".into()]),
        )
        .unwrap();
    let mut worker = Worker {
        adapter: &mut adapter,
        wire: wire.as_ref(),
        forecast_seen: false,
    };
    let mut ems = EnergyManagement::default();
    let options = RunOptions {
        mode: Some(Mode::Prediction),
        start_datetime: Some(datetime_utc(OBSERVATION).unwrap()),
        ..Default::default()
    };
    ems.run_mut(&mut config, &mut measurement, &mut worker, &options)
        .unwrap();
    assert!(worker.forecast_seen);
    assert_eq!(ems.stage(), eos_ems::Stage::Idle);
    assert_eq!(ems.log.len(), 1);
    assert!(ems.log[0].contains("flow unavailable"), "{:?}", ems.log);
    assert!(wire.fixtures.unanswered().is_empty());
    assert_ne!(
        config.get_nested_value("server/port").unwrap().str(),
        "65535"
    );
    assert_eq!(adapter.diagnostics().len(), 1);
    assert!(adapter.diagnostics()[0].kind.is_error());
    assert!(measurement.measurement_channel("sensor.load").is_ok());
}
