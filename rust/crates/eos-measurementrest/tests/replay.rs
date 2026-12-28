//! Stateful measurement exchanges from parity/rest/golden against real worker services.

use std::{
    fs,
    path::{Path, PathBuf},
};

use eos_config::config::{ConfigEos, Inputs};
use eos_config::measurement::{create, refresh};
use eos_coremodel::pyjson::loads;
use eos_data::sequence::SequenceSettings;
use eos_ems::EnergyManagement;
use eos_http::app::{Reply, ResponseModel};
use eos_http::encode::render_reply;
use eos_http::eosroutes::ROUTES;
use eos_http::log::MemoryLog;
use eos_http::parity::{Pins, instant_us};
use eos_http::problem;
use eos_http::request::Request;
use eos_http::response::Response;
use eos_http::router::PathPattern;
use eos_measurementrest::{State, handle};
use eos_pydantic::value::{Dict, Value};
use eos_time::context::with_context;
use serde_json::Value as Json;

struct Root(PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The settings of the server's sequences, see eos-server's `installation.rs`.
fn settings(config: &ConfigEos) -> SequenceSettings {
    let zone = config.get_nested_value("general/timezone").unwrap();
    SequenceSettings {
        timezone: zone.as_str_like().map(str::to_owned),
        ..SequenceSettings::default()
    }
}

fn worker(now: &str, run: impl FnOnce(&mut State<'_>, &Inputs)) {
    let dir = std::env::temp_dir().join(format!(
        "eos-measurement-{}",
        eos_coremodel::pydantic::uuid4()
    ));
    fs::create_dir(&dir).unwrap();
    let root = Root(dir);
    let path = root.0.to_str().unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/akkudoktoreos")
        .canonicalize()
        .unwrap();
    let inputs = Inputs {
        cwd: root.0.clone(),
        environ: vec![
            ("EOS_DIR".into(), path.into()),
            ("EOS_CONFIG_DIR".into(), path.into()),
        ],
        user_data_dir: format!("{path}/data"),
        user_config_dir: format!("{path}/config"),
        version: "0.4.0rc7.dev2612111285354784".into(),
        package_root: package.to_str().unwrap().into(),
        cli: Dict::new(),
    };
    with_context(Pins::new(instant_us(now).unwrap()).context(), || {
        let mut config = ConfigEos::live(inputs.clone(), &Dict::new()).unwrap();
        let mut measurement = create(&config, settings(&config)).unwrap();
        let mut ems = EnergyManagement::default();
        run(
            &mut State {
                config: &mut config,
                measurement: &mut measurement,
                ems: &mut ems,
            },
            &inputs,
        );
    });
}

fn request(method: &str, target: &str, body: &str) -> Request {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Request {
        method: method.into(),
        scheme: "http".into(),
        http_version: "1.1".into(),
        headers: vec![(b"content-type".to_vec(), b"application/json".to_vec())],
        path: path.into(),
        raw_path: path.as_bytes().to_vec(),
        query_string: query.as_bytes().to_vec(),
        body: body.as_bytes().to_vec(),
        ..Request::default()
    }
}

fn dispatch(state: &mut State<'_>, mut req: Request) -> Response {
    let (row, params) = ROUTES
        .iter()
        .filter(|row| row.0 == req.method && row.1.starts_with("/v1/measurement/"))
        .find_map(|row| {
            PathPattern::compile(row.1)
                .unwrap()
                .matches(&req.path)
                .map(|p| (row, p))
        })
        .unwrap();
    req.path_params = params;
    handle(row, req.clone(), state)
        .and_then(|reply| render_reply(reply, &ResponseModel::None, row.1))
        .unwrap_or_else(|error| problem::handle(&error, &req, &MemoryLog::default()))
}

fn headers(items: &Json) -> Vec<(String, Vec<u8>)> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_ascii_lowercase(),
                pair[1].as_str().unwrap().as_bytes().to_vec(),
            )
        })
        .collect()
}

const ESTIMATE: &str = "devices/batteries/bat1/capacity_estimate";

fn replay(case: &str, count: usize) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../../parity/rest/golden/{case}.json"));
    let fixture: Json = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(fixture["case"], case);
    worker(
        fixture["setup"]["now"].as_str().unwrap(),
        |state, inputs| {
            let mut seen = 0;
            let mut saved = None;
            for exchange in fixture["exchanges"].as_array().unwrap() {
                let input = &exchange["request"];
                let expected = &exchange["response"];
                let label = exchange["label"].as_str().unwrap();
                let target = input["target"].as_str().unwrap();
                let body = || input["body"]["text"].as_str().unwrap();
                // The configuration routes belong to the server. Apply their input
                // to the live settings and read back the stored estimate through it.
                let response = if matches!(
                    target,
                    "/v1/config/measurement" | "/v1/config/general" | "/v1/config"
                ) {
                    let value = loads(body()).unwrap();
                    let result = if target == "/v1/config" {
                        let Value::Dict(update) = value else { panic!() };
                        state.config.merge_settings_from_dict(&update)
                    } else {
                        let path = target.strip_prefix("/v1/config/").unwrap();
                        state.config.set_nested_value(path, &value)
                    };
                    if expected["status"] == 400 {
                        result.unwrap_err();
                    } else {
                        result.unwrap();
                        let common = settings(state.config);
                        refresh(state.config, state.measurement, common).unwrap();
                    }
                    continue;
                } else if target.strip_prefix("/v1/config/") == Some(ESTIMATE) {
                    let stored = state.config.get_nested_value(ESTIMATE).unwrap();
                    let encoded = state.config.value_json_data(&stored).unwrap();
                    saved = Some(encoded.repr());
                    render_reply(Reply::Content(encoded), &ResponseModel::None, target).unwrap()
                } else if target.starts_with("/v1/measurement/") {
                    let mut req = request(input["method"].as_str().unwrap(), target, body());
                    req.headers = headers(&input["headers"])
                        .into_iter()
                        .map(|(name, val)| (name.into_bytes(), val))
                        .collect();
                    seen += 1;
                    dispatch(state, req)
                } else {
                    continue;
                };
                let actual = String::from_utf8(response.body).unwrap();
                assert_eq!(
                    response.status,
                    expected["status"].as_u64().unwrap() as u16,
                    "{case} {label}: {actual}"
                );
                assert_eq!(
                    actual,
                    expected["body"]["text"].as_str().unwrap(),
                    "{case} {label}"
                );
                let mut expected = headers(&expected["headers"]);
                if !target.starts_with("/v1/measurement/") {
                    // Rendered above. `eos-server` replays the entity tag of the endpoint.
                    expected.retain(|(name, _)| name != "etag");
                }
                assert_eq!(response.headers, expected, "{case} {label}");
                if case == "d/battery_capacity" {
                    assert_eq!(state.measurement.sequence.len(), 9);
                    assert_eq!(
                        state
                            .config
                            .get_nested_value("devices/batteries/bat1/capacity_wh")
                            .unwrap()
                            .repr(),
                        "8000"
                    );
                    if label == "estimate" {
                        assert!(matches!(
                            state.config.get_nested_value(ESTIMATE).unwrap(),
                            Value::None
                        ));
                    }
                }
            }
            assert_eq!(seen, count, "{case}");
            if case == "d/battery_capacity" {
                // The final refused estimate must leave the saved result intact.
                state.config.to_config_file().unwrap();
                let reloaded = ConfigEos::live(inputs.clone(), &Dict::new()).unwrap();
                let stored = reloaded.get_nested_value(ESTIMATE).unwrap();
                assert_eq!(
                    reloaded.value_json_data(&stored).unwrap().repr(),
                    saved.unwrap()
                );
            }
        },
    );
}

#[test]
fn defaults() {
    replay("a/measurement", 13);
}
#[test]
fn floats_and_repeated_parameters() {
    replay("a/wire", 7);
}
#[test]
fn request_validation() {
    replay("b/measurement", 67);
}
#[test]
fn writes_reads_and_deletes() {
    replay("d/measurement", 23);
}
#[test]
fn local_times_of_the_location_and_text() {
    replay("d/measurement_times", 41);
}
#[test]
fn sparse_series_dst_and_energy() {
    replay("d/measurement_reads", 26);
}
#[test]
fn household() {
    replay("d/household", 2);
}
#[test]
fn battery_capacity() {
    replay("d/battery_capacity", 4);
}

const NOW: &str = "2026-09-16T08:20:30.123456Z";

#[test]
fn validation_retains_field_locations_before_problem_rendering() {
    worker(NOW, |state, _| {
        for (endpoint, req, kind, loc) in [
            (
                "get_energy",
                request(
                    "GET",
                    "/v1/measurement/energy?key=meter&start=2026-09-16T08:00:00Z&end=2026-09-16T09:00:00Z&interval_seconds=0",
                    "",
                ),
                "greater_than",
                "('query', 'interval_seconds')",
            ),
            (
                "put_samples",
                request(
                    "PUT",
                    "/v1/measurement/samples",
                    r#"[{"key":"meter","value":2}]"#,
                ),
                "missing",
                "('body', 0, 'date_time')",
            ),
        ] {
            let row = ROUTES.iter().find(|row| row.2 == endpoint).unwrap();
            let Err(problem::Raised::Validation(error)) = handle(row, req, state) else {
                panic!("expected request validation error for {endpoint}")
            };
            let [Value::Dict(detail)] = error.errors.as_slice() else {
                panic!("{}", error.text())
            };
            assert_eq!(detail.get_str("type").unwrap().as_str_like(), Some(kind));
            assert_eq!(detail.get_str("loc").unwrap().repr(), loc);
        }
    });
}

fn configure(state: &mut State<'_>, json: &str) {
    let Value::Dict(update) = loads(json).unwrap() else {
        panic!()
    };
    state.config.merge_settings_from_dict(&update).unwrap();
    let common = settings(state.config);
    refresh(state.config, state.measurement, common).unwrap();
}

fn call(state: &mut State<'_>, method: &str, target: &str, body: &str, status: u16) -> Json {
    let response = dispatch(state, request(method, target, body));
    let payload: Json = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(response.status, status, "{target} {payload}");
    payload
}

#[test]
fn refresh_keeps_undated_imports_and_exposes_device_keys() {
    worker(NOW, |s, _| {
        configure(
            s,
            r#"{"measurement":{"load_emr_keys":["meter"]},"optimization":{"interval_sec":900}}"#,
        );
        assert!(s.ems.start_datetime().is_none());
        call(
            s,
            "PUT",
            "/v1/measurement/data",
            r#"{"meter":[2.0,3.0],"interval":"15 minutes"}"#,
            200,
        );
        assert!(s.ems.start_datetime().is_some());
        configure(
            s,
            r#"{"devices":{"batteries":{"storage":{}}},"measurement":{"channels":{"present":{"quantity":"presence","unit":"1"}}}}"#,
        );
        let keys = call(s, "GET", "/v1/measurement/keys", "", 200);
        let keys = keys.as_array().unwrap();
        for key in ["storage-soc-factor", "present", "meter"] {
            assert!(keys.contains(&Json::from(key)), "{keys:?}");
        }
        let raw = call(
            s,
            "GET",
            "/v1/measurement/series?key=meter&interval=bad",
            "",
            200,
        );
        assert_eq!(raw["data"]["2026-09-16T08:15:00Z"], 2.0);
        assert_eq!(raw["data"]["2026-09-16T08:30:00Z"], 3.0);
        call(
            s,
            "PUT",
            "/v1/measurement/value?key=storage-soc-factor&datetime=2026-09-16T08:30:00Z&value=0.73",
            "",
            200,
        );
        call(
            s,
            "GET",
            "/v1/measurement/samples?key=storage-soc-factor&start=2026-09-16T08:00:00Z&end=2026-09-16T09:00:00Z",
            "",
            422,
        );
    });
}

#[test]
fn invalid_batches_are_atomic_and_unknown_presence_retains_quality() {
    worker(NOW, |s, _| {
        configure(
            s,
            r#"{"measurement":{"channels":{"present":{"quantity":"presence","unit":"1"}}}}"#,
        );
        let samples = "/v1/measurement/samples";
        call(
            s,
            "PUT",
            samples,
            r#"[{"key":"present","date_time":"2026-09-16T08:00:00Z","value":1},{"key":"present","date_time":"2026-09-16T08:30:00Z","value":2}]"#,
            422,
        );
        assert!(s.measurement.sequence.is_empty());
        call(
            s,
            "PUT",
            samples,
            r#"[{"key":"present","date_time":"2026-09-16T08:00:00Z","value":null,"quality":{"status":"unavailable","generation":"new","reset":true}}]"#,
            200,
        );
        let rows = call(
            s,
            "GET",
            "/v1/measurement/samples?key=present&start=2026-09-16T08:00:00Z&end=2026-09-16T09:00:00Z",
            "",
            200,
        );
        assert_eq!(
            rows,
            serde_json::json!([{"key":"present","date_time":"2026-09-16T08:00:00Z","value":null,"quality":{"status":"unavailable","generation":"new","reset":true}}])
        );
        call(
            s,
            "GET",
            "/v1/measurement/energy?key=present&start=2026-09-16T08:00:00Z&end=2026-09-16T09:00:00Z",
            "",
            422,
        );
        call(
            s,
            "GET",
            "/v1/measurement/samples?key=present&start=2026-01-01T08:00:00Z&end=2026-09-16T09:00:00Z",
            "",
            422,
        );
    });
}

#[test]
fn series_errors_and_limits_preserve_existing_readings() {
    worker(NOW, |s, _| {
        configure(s, r#"{"measurement":{"load_emr_keys":["meter"]}}"#);
        let target = "/v1/measurement/series?key=meter";
        let initial = call(
            s,
            "PUT",
            target,
            r#"{"data":{"2026-09-16T08:00:00Z":1,"2026-09-16T10:00:00+02:00":2},"dtype":"int64"}"#,
            200,
        );
        assert_eq!(
            initial["data"],
            serde_json::json!({"2026-09-16T08:00:00Z":2.0})
        );
        for (body, status) in [
            (r#"{"data":{"not-a-date":1}}"#, 422),
            (r#"{"data":{},"tz":"Mars/Olympus"}"#, 422),
            (r#"{"data":{"2026-09-16T08:00:00Z":"bad"}}"#, 400),
            (
                r#"{"data":{"2026-09-16T08:00:00Z":3,"2026-09-16T09:00:00Z":{}}}"#,
                400,
            ),
        ] {
            call(s, "PUT", target, body, status);
        }
        call(
            s,
            "DELETE",
            "/v1/measurement/range?key=meter&start_datetime=bad",
            "",
            400,
        );
        call(
            s,
            "GET",
            "/v1/measurement/energy?key=meter&start=2026-09-16T00:00:00Z&end=2026-09-17T00:00:00Z&interval_seconds=1",
            "",
            422,
        );
        assert_eq!(call(s, "GET", target, "", 200), initial);
    });
}
