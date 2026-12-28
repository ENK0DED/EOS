//! Offline replay of the energy management rows of `parity/rest/golden`.
//! Configuration, measurement and prediction writes are inputs of these tests.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use base64::Engine;
use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_ems::{EnergyManagement, Error, Published, Result, Services, Stage};
use eos_emsrest::{State, handle, with_legacy};
use eos_http::{
    app::{App, ResponseModel},
    body::json_loads,
    encode::render_reply,
    eosroutes::{ROUTES, stub_routes},
    log::MemoryLog,
    parity::{Pins, instant_us},
    parse::{Framing, Head},
    request::Request,
    response::Response,
    router::Routed,
};
use eos_legacy::Legacy;
use eos_optimization::{devices::ResourceRegistry, forecast::RawSeries, solution::PlanningOutcome};
use eos_pydantic::value::{Dict, Value};
use eos_time::{
    context::with_context, datetime::DateTime, datetimeutil::from_timestamp, timedelta::Num,
    tz::TzArg,
};
use serde_json::Value as Json;
use std::{collections::HashMap, sync::Arc};
use support::World;

fn bytes(body: &Json) -> Vec<u8> {
    if let Some(text) = body["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(body["zlib"].as_str().unwrap())
        .unwrap();
    miniz_oxide::inflate::decompress_to_vec_zlib(&bytes).unwrap()
}

fn request(input: &Json) -> Request {
    let target = input["target"].as_str().unwrap();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let body = bytes(&input["body"]);
    let head = Head {
        method: input["method"].as_str().unwrap().into(),
        target: target.as_bytes().to_vec(),
        version: (1, 1),
        headers: input["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                (
                    h[0].as_str().unwrap().to_ascii_lowercase().into_bytes(),
                    h[1].as_str().unwrap().as_bytes().to_vec(),
                )
            })
            .collect(),
        framing: Framing::Length(body.len() as u64),
        upgrade: false,
    };
    let mut request = Request::from_head(&head, path.as_bytes(), query.as_bytes(), None, None);
    request.body = body;
    request
}

#[derive(Default)]
struct Worker {
    forecasts: HashMap<String, RawSeries>,
    stages: Vec<Stage>,
    veto: Option<Error>,
    notifications: usize,
}

impl Services for Worker {
    fn raw_series_with_config(&mut self, _: &ConfigEos, key: &str) -> Result<Option<RawSeries>> {
        Ok(self.forecasts.get(key).cloned())
    }

    fn update_prediction_with_config(
        &mut self,
        _: &ConfigEos,
        _: &DateTime,
        _: &mut Measurement,
        enable: bool,
        update: bool,
    ) -> Result<()> {
        assert!(!enable && !update);
        self.stages.push(Stage::ForecastRetrieval);
        Ok(())
    }

    fn adapter_mut(
        &mut self,
        _: &mut ConfigEos,
        stage: Stage,
        _: &DateTime,
        _: &DateTime,
        _: &mut Measurement,
        published: Option<&Published>,
    ) -> Result<()> {
        if stage == Stage::ControlDispatch {
            assert!(published.is_some());
        }
        self.stages.push(stage);
        Ok(())
    }

    fn notify(&mut self, url: &str, event: &Json) -> Result<()> {
        assert_eq!(url, "https://example.invalid/ready");
        assert_eq!(event["event"], "optimization_completed");
        self.notifications += 1;
        Ok(())
    }

    fn before_publish(&mut self, _: &PlanningOutcome<'_>) -> Result<()> {
        self.stages.push(Stage::Optimization);
        self.veto.take().map_or(Ok(()), Err)
    }
}

struct Server {
    _world: World,
    app: App,
    config: ConfigEos,
    measurement: Measurement,
    ems: EnergyManagement,
    worker: Worker,
    legacy: Legacy,
    resources: ResourceRegistry,
}

impl Server {
    fn new(trace: &Json) -> Self {
        let world = World::new("emsrest");
        let mut config = world
            .config(
                vec![
                    ("EOS_DIR".into(), world.text.clone()),
                    ("EOS_CONFIG_DIR".into(), world.text.clone()),
                ],
                Dict::new(),
                &Dict::new(),
            )
            .unwrap();
        let first = &trace["exchanges"][0]["request"];
        if first["target"] == "/v1/config" {
            let Value::Dict(update) = json_loads(&bytes(&first["body"])).unwrap() else {
                panic!()
            };
            config.merge_settings_from_dict(&update).unwrap();
        }
        let Value::List(keys) = config.get_nested_value("devices/measurement_keys").unwrap() else {
            panic!()
        };
        let measurement = Measurement::new(
            config.section("measurement").unwrap(),
            &keys.iter().map(Value::str).collect::<Vec<_>>(),
        )
        .unwrap();
        let mut app = App::new(Arc::new(MemoryLog::default()));
        app.insert_front(stub_routes().unwrap());
        let mut ems = EnergyManagement::default();
        ems.package_root = support::package_root().into();
        ems.frozen_search = true;
        Self {
            _world: world,
            app,
            config,
            measurement,
            ems,
            worker: Worker::default(),
            legacy: Legacy::default(),
            resources: ResourceRegistry::default(),
        }
    }

    fn answer(&mut self, mut request: Request) -> Response {
        let Routed::Route(index, params) = self.app.resolve(&request) else {
            panic!("{}", request.path)
        };
        let row = &ROUTES[index];
        request.path_params = params;
        let mut state = State {
            config: &mut self.config,
            measurement: &mut self.measurement,
            ems: &mut self.ems,
            services: &mut self.worker,
            legacy: &mut self.legacy,
            resources: &mut self.resources,
        };
        handle(row, request.clone(), &mut state)
            .and_then(|reply| render_reply(reply, &ResponseModel::None, row.1))
            .unwrap_or_else(|error| self.app.raised(&error, &request))
    }

    fn import(&mut self, req: &Request) {
        let start = self
            .ems
            .ensure_start_datetime(&self.config)
            .unwrap()
            .int_timestamp()
            .unwrap();
        let values: HashMap<String, Vec<f64>> = serde_json::from_slice(&req.body).unwrap();
        for (key, values) in values {
            let records = values
                .into_iter()
                .enumerate()
                .map(|(i, v)| ((start + i as i64 * 3600) * 1_000_000_000, v))
                .collect();
            self.worker.forecasts.insert(key, RawSeries { records });
        }
    }

    fn measure(&mut self, req: &Request) {
        let us = instant_us(&req.query_param("datetime").unwrap()).unwrap();
        let at = from_timestamp(Num::Float(us as f64 / 1e6), &TzArg::Local).unwrap();
        let key = req.query_param("key").unwrap();
        let value = req.query_param("value").unwrap().parse().unwrap();
        self.measurement
            .sequence
            .update_value(&at, vec![(key, Value::Float(value))])
            .unwrap();
    }
}

fn compare(actual: Response, expected: &Json, label: &str) {
    assert_eq!(
        actual.status,
        expected["status"].as_u64().unwrap() as u16,
        "{label}: {}",
        String::from_utf8_lossy(&actual.body)
    );
    let body = bytes(&expected["body"]);
    if actual.body != body {
        let i = actual
            .body
            .iter()
            .zip(&body)
            .take_while(|(a, b)| a == b)
            .count();
        let near = |bytes: &[u8]| {
            String::from_utf8_lossy(&bytes[i.saturating_sub(40)..(i + 90).min(bytes.len())])
                .into_owned()
        };
        panic!(
            "{label}, byte {i}: got {:?}, expected {:?}",
            near(&actual.body),
            near(&body)
        );
    }
    let headers = expected["headers"].as_array().unwrap();
    assert_eq!(actual.headers.len(), headers.len(), "{label}");
    for pair in headers {
        assert_eq!(
            actual.header(pair[0].as_str().unwrap()),
            Some(pair[1].as_str().unwrap().as_bytes()),
            "{label}"
        );
    }
}

fn replay(text: &str, count: usize) {
    let trace: Json = serde_json::from_str(text).unwrap();
    let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
    let mut server = with_context(pins.context(), || Server::new(&trace));
    let mut checked = 0;
    eos_emplan::emplan::ids::with_rest_uuids(|| {
        for exchange in trace["exchanges"].as_array().unwrap() {
            with_context(pins.context(), || {
                let req = request(&exchange["request"]);
                let label = exchange["label"].as_str().unwrap();
                match req.path.as_str() {
                    "/__parity/clock" => {
                        let time: Json = serde_json::from_slice(&req.body).unwrap();
                        pins.set_clock(instant_us(time["now"].as_str().unwrap()).unwrap());
                    }
                    t if t.starts_with("/v1/prediction/import/") => server.import(&req),
                    "/v1/measurement/value" if trace["case"] == "e/configured" => {
                        server.measure(&req)
                    }
                    "/v1/resource/status"
                    | "/optimize"
                    | "/v1/optimize"
                    | "/visualization_results.pdf" => {
                        compare(server.answer(req), &exchange["response"], label);
                        checked += 1;
                    }
                    t if t.starts_with("/v1/energy-management/") && !t.ends_with('/') => {
                        compare(server.answer(req), &exchange["response"], label);
                        checked += 1;
                    }
                    _ => {}
                }
            });
        }
    });
    assert_eq!(checked, count, "{}", trace["case"]);
}

macro_rules! case {
    ($name:ident, $file:literal, $count:literal) => {
        #[test]
        fn $name() {
            replay(
                include_str!(concat!("../../../../parity/rest/golden/", $file, ".json")),
                $count,
            );
        }
    };
}

case!(no_plan, "a/energy_management", 9);
case!(optimize, "a/optimize", 4);
case!(resource, "a/resource", 3);
case!(unicode, "a/wire", 2);
case!(unknown, "a/docs", 2);
case!(invalid_resource, "b/resource", 13);
case!(actuator_history, "d/measurement_reads", 8);
case!(validation, "b/energy_management", 33);
case!(configured_compatibility, "e/compatibility", 19);
case!(restricted_discharge, "e/restricted_discharge", 4);
case!(stored_inputs, "e/configured", 15);
case!(overrides, "e/run", 11);
case!(sequence, "e/sequence", 33);
case!(hourly, "f/optimize", 7);

fn fixture(name: &str) -> Json {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../../parity/rest/golden/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn exchange<'a>(trace: &'a Json, label: &str) -> &'a Json {
    trace["exchanges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["label"] == label)
        .unwrap()
}

#[test]
fn battery_range_errors_keep_the_planning_status() {
    let trace = fixture("e/run");
    let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
    with_context(pins.context(), || {
        let mut server = Server::new(&trace);
        let native = request(&exchange(&trace, "run")["request"]);
        let configured = fixture("e/compatibility");
        let optimize = request(&exchange(&configured, "optimize")["request"]);
        for (request, status, class) in [
            (native, 422, "BatterySocRangeError"),
            (optimize, 503, "BatteryResolutionError"),
        ] {
            // Invalid min/max settings themselves are already rejected by ConfigEos.
            // Simulate a later failure to resolve the battery against its profile.
            server.worker.veto = Some(Error::new(class, "Empty SoC range."));
            let response = server.answer(request);
            let detail = String::from_utf8_lossy(&response.body);
            assert_eq!(response.status, status, "{detail}");
            assert!(detail.contains("SoC"), "{detail}");
        }
    });
}

#[test]
fn scheduled_publication_and_rejected_replacement() {
    let trace = fixture("e/run");
    let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
    with_context(pins.context(), || {
        let mut server = Server::new(&trace);
        server
            .config
            .assign("ems", "mode", "OPTIMIZATION".into())
            .unwrap();
        server
            .config
            .assign("ems", "notify_url", "https://example.invalid/ready".into())
            .unwrap();
        let hourly = fixture("a/optimize");
        let post = request(&exchange(&hourly, "hourly")["request"]);
        let report = request(&exchange(&hourly, "report")["request"]);
        let genetic0 = request(&exchange(&trace, "genetic0")["request"]);
        assert_eq!(server.answer(post).status, 200);
        let before = server.answer(genetic0.clone());
        assert_eq!(before.status, 200);
        let hourly_pdf = server.answer(report.clone());
        assert!(server.worker.stages.is_empty());
        assert!(server.ems.plan().is_none());

        // The schedule has no runtime request. Supply the recorded provider inputs.
        let imports = fixture("e/configured");
        for x in imports["exchanges"].as_array().unwrap() {
            if x["label"].as_str().unwrap().starts_with("import ") {
                server.import(&request(&x["request"]));
            }
        }
        let mut schedule = eos_ems::Schedule::default();
        assert!(
            schedule
                .tick_mut(
                    || 400.,
                    &mut server.ems,
                    &mut server.config,
                    &mut server.measurement,
                    &mut with_legacy(&mut server.worker, &mut server.legacy),
                )
                .unwrap()
        );
        assert_eq!(server.worker.notifications, 1);
        assert!(
            server
                .worker
                .stages
                .starts_with(&[Stage::DataAcquisition, Stage::ForecastRetrieval])
        );
        assert!(
            server
                .worker
                .stages
                .ends_with(&[Stage::Optimization, Stage::ControlDispatch])
        );
        let scheduled = server.answer(genetic0.clone());
        assert_eq!(scheduled.status, 200);
        assert_ne!(before.body, scheduled.body);
        assert_eq!(server.answer(report.clone()), hourly_pdf);
        let plan = request(&exchange(&trace, "plan")["request"]);
        let pdf = request(&exchange(&trace, "genetic pdf")["request"]);
        let last_plan = server.answer(plan.clone());
        let last_pdf = server.answer(pdf.clone());
        assert_eq!((last_plan.status, last_pdf.status), (200, 200));

        let configured = fixture("e/compatibility");
        let optimize = request(&exchange(&configured, "optimize")["request"]);
        server.worker.stages.clear();
        server.worker.veto = Some(Error::new(
            "LegacyRepresentationError",
            "Unavailable ceiling.",
        ));
        let failure = server.answer(optimize.clone());
        assert_eq!(failure.status, 409);
        let problem: Json = serde_json::from_slice(&failure.body).unwrap();
        assert_eq!(
            problem["detail"],
            "Unavailable ceiling. Use /v1/energy-management/run."
        );
        server.worker.veto = Some(Error::new("RuntimeError", "private diagnostic"));
        let failure = server.answer(optimize);
        assert_eq!(failure.status, 500);
        assert!(!String::from_utf8_lossy(&failure.body).contains("private diagnostic"));
        assert!(!server.worker.stages.contains(&Stage::ControlDispatch));
        assert_eq!(server.worker.notifications, 1);
        assert_eq!(server.answer(plan), last_plan);
        assert_eq!(server.answer(pdf), last_pdf);
        assert_eq!(server.answer(genetic0), scheduled);
        assert_eq!(server.answer(report), hourly_pdf);
    });
}

#[test]
fn rejected_hourly_run_preserves_report_and_solution() {
    let trace = fixture("f/optimize");
    let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
    with_context(pins.context(), || {
        let mut server = Server::new(&trace);
        let invalid = fixture("b/energy_management");
        for x in [
            exchange(&trace, "optimize"),
            exchange(&invalid, "hourly with a device id twice"),
            exchange(&trace, "report"),
            exchange(&trace, "genetic0"),
        ] {
            compare(
                server.answer(request(&x["request"])),
                &x["response"],
                x["label"].as_str().unwrap(),
            );
        }
    });
}

#[test]
fn resource_actuator_and_missing_actuator_are_distinct() {
    let trace = fixture("a/resource");
    let mut server = Server::new(&trace);
    let mut put = request(&exchange(&trace, "put")["request"]);
    let mut get = request(&exchange(&trace, "get")["request"]);
    put.query_string.extend_from_slice(b"&actuator_id=");
    let status = server.answer(put.clone());
    assert_eq!(status.status, 200);
    assert_eq!(server.answer(get.clone()).status, 404);
    get.query_string.extend_from_slice(b"&actuator_id=");
    put.body = br#"{"type":"unknown"}"#.to_vec();
    assert_eq!(server.answer(put).status, 422);
    assert_eq!(server.answer(get), status);
}
