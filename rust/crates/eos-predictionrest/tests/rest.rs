//! Frozen REST replays and side effects for the forecast routes of server/eos.py.

#[path = "../../eos-config/tests/support/mod.rs"]
mod config;
mod support;

use base64::Engine;
use config::World;
use eos_coremodel::pyjson;
use eos_data::{
    measurement::Measurement,
    timestamp::{datetime_utc, instant_us, parse_datetime},
};
use eos_http::{
    app::{App, Reply},
    eosroutes::ROUTES,
    parity::Pins,
    request::Request,
    response::Response,
    router::PathPattern,
};
use eos_prediction::Prediction;
use eos_predictionrest::{State, handle};
use eos_pydantic::value::{Dict, Value};
use eos_time::context::with_context;
use serde_json::{Value as Json, json};
use std::path::Path;
use support::{Worker, databases};

fn body(value: &Json) -> Vec<u8> {
    if let Some(text) = value["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    let binary = base64::engine::general_purpose::STANDARD
        .decode(value["zlib"].as_str().unwrap())
        .unwrap();
    miniz_oxide::inflate::decompress_to_vec_zlib(&binary).unwrap()
}

fn run(fixtures: &Json, test: impl FnOnce(&mut State<'_>)) -> Vec<(bool, bool)> {
    run_worker(fixtures, false, test)
}

fn run_worker(
    fixtures: &Json,
    fail_run: bool,
    test: impl FnOnce(&mut State<'_>),
) -> Vec<(bool, bool)> {
    let w = World::new("predictionrest");
    let mut config = w
        .config(
            vec![
                ("EOS_DIR".into(), w.text.clone()),
                ("EOS_CONFIG_DIR".into(), w.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    let mut prediction = Prediction::new(&config).unwrap();
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let mut runtime = Worker::new(&w.root, fixtures, &mut prediction);
    runtime.fail_run = fail_run;
    test(&mut State {
        config: &mut config,
        prediction: &mut prediction,
        measurement: &mut measurement,
        runtime: &mut runtime,
        modules: || Ok(databases().modules.names()),
        inverters: || Ok(databases().inverters.names()),
    });
    runtime.updates
}

fn send(
    state: &mut State<'_>,
    method: &str,
    target: &str,
    headers: &Json,
    body: Vec<u8>,
) -> Response {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (row, path_params) = ROUTES
        .iter()
        .filter(|row| row.0 == method)
        .find_map(|r| {
            PathPattern::compile(r.1)
                .unwrap()
                .matches(path)
                .map(|p| (r, p))
        })
        .unwrap();
    let request = Request {
        method: method.to_owned(),
        path: path.to_owned(),
        raw_path: path.as_bytes().to_vec(),
        path_params,
        query_string: query.as_bytes().to_vec(),
        body,
        headers: headers
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap().to_ascii_lowercase().into_bytes(),
                    pair[1].as_str().unwrap().as_bytes().to_vec(),
                )
            })
            .collect(),
        ..Default::default()
    };
    match handle(row, request.clone(), state) {
        Ok(Reply::Response(response)) => response,
        Ok(Reply::Content(_)) => panic!("missing response model"),
        Err(e) => App::default().raised(&e, &request),
    }
}

fn compare(label: &str, response: Response, expected: &Json) {
    assert_eq!(
        response.status,
        expected["status"],
        "{label}: {}",
        String::from_utf8_lossy(&response.body)
    );
    let bytes = body(&expected["body"]);
    if bytes != response.body {
        let i = bytes
            .iter()
            .zip(&response.body)
            .position(|(a, b)| a != b)
            .unwrap_or(bytes.len().min(response.body.len()));
        let around = |b: &[u8]| {
            String::from_utf8_lossy(&b[i.saturating_sub(40)..(i + 140).min(b.len())]).into_owned()
        };
        panic!(
            "{label}, byte {i}, expected {}, got {}",
            around(&bytes),
            around(&response.body)
        );
    }
    let headers: Vec<_> = response
        .headers
        .iter()
        .map(|(key, value)| json!([key, std::str::from_utf8(value).unwrap()]))
        .collect();
    assert_eq!(json!(headers), expected["headers"], "{label}");
}

fn replay(name: &str, count: usize) -> Vec<(bool, bool)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../parity/rest/golden");
    let case: Json =
        serde_json::from_slice(&std::fs::read(root.join(format!("{name}.json"))).unwrap()).unwrap();
    let now = parse_datetime(case["setup"]["now"].as_str().unwrap()).unwrap();
    with_context(Pins::new(instant_us(&now).unwrap()).context(), || {
        run(&case["setup"]["fixtures"], |state| {
            let mut sent = 0;
            for exchange in case["exchanges"].as_array().unwrap() {
                let req = &exchange["request"];
                let method = req["method"].as_str().unwrap();
                let target = req["target"].as_str().unwrap();
                let bytes = body(&req["body"]);
                // Apply adjacent config writes to the same worker, and verify GET side
                // effects without binding another owner's routes.
                if target.starts_with("/v1/prediction/pv-adaptive/") {
                    continue;
                }
                if target.starts_with("/v1/config") {
                    if method == "GET" {
                        assert_eq!(
                            state
                                .config
                                .get_nested_value("elecprice/provider")
                                .unwrap()
                                .str(),
                            "ElecPriceAkkudoktor"
                        );
                    } else {
                        let value = pyjson::loads(std::str::from_utf8(&bytes).unwrap()).unwrap();
                        if target == "/v1/config" {
                            let Value::Dict(settings) = value else {
                                panic!("expected settings")
                            };
                            state.config.merge_settings_from_dict(&settings).unwrap();
                        } else {
                            state
                                .config
                                .set_nested_value(
                                    target.strip_prefix("/v1/config/").unwrap(),
                                    &value,
                                )
                                .unwrap();
                        }
                    }
                    continue;
                }
                if target == "/v1/admin/database/save" {
                    state.prediction.save().unwrap();
                    continue;
                }
                if target.starts_with("/v1/measurement/series") {
                    let series = state
                        .measurement
                        .sequence
                        .key_to_raw_series("gesamtlast_emr", None, None, true)
                        .unwrap();
                    let expected: Json =
                        serde_json::from_slice(&body(&exchange["response"]["body"])).unwrap();
                    assert_eq!(expected["data"].as_object().unwrap().len(), series.len());
                    for (instant, value) in series.items() {
                        let key = datetime_utc(instant).unwrap().to_iso8601_string().unwrap();
                        let Value::Float(kwh) = value else {
                            panic!("expected kWh")
                        };
                        assert_eq!(expected["data"][key], kwh);
                    }
                    continue;
                }
                let response = send(state, method, target, &req["headers"], bytes);
                compare(
                    &format!("{name}/{}", exchange["label"]),
                    response,
                    &exchange["response"],
                );
                sent += 1;
            }
            assert_eq!(sent, count, "{name}");
        })
    })
}

#[test]
fn providers_keys_and_cec_catalogs() {
    assert_eq!(replay("a/prediction", 12), [(false, false); 2]);
}

#[test]
fn validation() {
    assert!(replay("b/prediction", 16).is_empty());
    assert_eq!(replay("b/legacy", 12), [(false, true)]);
}

#[test]
fn import_read_and_delete() {
    replay("d/prediction", 12);
    replay("d/prediction_reads", 28);
}

#[test]
fn local_times_of_the_location_and_rejected_imports() {
    replay("d/prediction_times", 27);
}

#[test]
fn updates() {
    assert_eq!(
        replay("d/update", 21),
        [
            (false, false),
            (false, false),
            (false, true),
            (false, true),
            (false, false)
        ]
    );
    assert_eq!(replay("d/update_pv", 9), [(false, false), (false, true)]);
}

#[test]
fn legacy_offline() {
    assert_eq!(replay("a/legacy", 4), [(false, true); 4]);
}

#[test]
fn legacy_load() {
    assert_eq!(replay("f/load", 4), [(false, true); 2]);
}

#[test]
fn legacy_remote_forecasts() {
    assert_eq!(replay("f/strompreis", 2), [(false, true); 2]);
    assert_eq!(replay("f/pvforecast", 2), [(false, true); 2]);
}

#[test]
fn legacy_ems_exception_handling_depends_on_route() {
    let updates = run_worker(&json!([]), true, |state| {
        for path in ["/pvforecast", "/gesamtlast_simple?year_energy=3400000"] {
            let result = request(state, "GET", path, "");
            assert_eq!(result.status, 404);
            assert_eq!(
                serde_json::from_slice::<Json>(&result.body).unwrap(),
                json!({"detail":"Can not update predictions: EMS unavailable", "status":404, "title":"HTTP Error", "type":"about:blank", "instance":path.split('?').next().unwrap()})
            );
        }
        for (method, path) in [("GET", "/strompreis"), ("POST", "/v1/prediction/update")] {
            let result = request(state, method, path, "");
            assert_eq!(result.status, 500);
            assert!(!String::from_utf8_lossy(&result.body).contains("EMS unavailable"));
        }
    });
    assert_eq!(
        updates,
        [(false, true), (false, true), (false, true), (false, false)]
    );
}

fn request(state: &mut State<'_>, method: &str, target: &str, data: &str) -> Response {
    send(
        state,
        method,
        target,
        &json!([["content-type", "application/json"]]),
        data.as_bytes().to_vec(),
    )
}

#[test]
fn forced_import_only_stamps_success_and_named_update_prunes_all_active_providers() {
    let now = instant_us(&parse_datetime("2026-09-16T08:20:30Z").unwrap()).unwrap();
    let pins = Pins::new(now);
    let updates = with_context(pins.context(), || {
        run(&json!([]), |state| {
            let path = "/v1/prediction/import/LoadImport?force_enable=true";
            let data = r#"{"start_datetime":"2026-09-14T07:30:00Z","interval":"30 minutes","loadforecast_power_w":[1,2,3]}"#;
            assert_eq!(request(state, "PUT", path, data).status, 200);
            let provider = state.prediction.provider_by_id("LoadImport").unwrap();
            let stamp = provider.update_datetime.as_ref().unwrap();
            assert_eq!(instant_us(stamp).unwrap(), now);
            assert_eq!(stamp.timezone_name().as_deref(), Some("Europe/Berlin"));
            assert!(
                state
                    .prediction
                    .enabled_provider_ids(state.config)
                    .is_empty()
            );
            state
                .config
                .set_nested_value("load/provider", &"LoadImport".into())
                .unwrap();
            let disabled = request(state, "GET", "/v1/prediction/providers?enabled=false", "");
            let ids: Vec<String> = serde_json::from_slice(&disabled.body).unwrap();
            assert_eq!(ids.len() + 1, state.prediction.provider_ids().len());
            assert!(!ids.iter().any(|id| id == "LoadImport"));
            assert!(ids.is_sorted());
            pins.set_clock(now + 1_000_000);
            with_context(pins.context(), || {
                assert_eq!(request(state, "PUT", path, "").status, 400);
            });
            let provider = state.prediction.provider_by_id("LoadImport").unwrap();
            assert_eq!(
                instant_us(provider.update_datetime.as_ref().unwrap()).unwrap(),
                now
            );
            assert_eq!(provider.sequence.records().unwrap().len(), 3);
            assert_eq!(
                request(state, "POST", "/v1/prediction/update/PVForecastImport", "").status,
                200
            );
            let series = state
                .prediction
                .key_to_raw_series(state.config, "loadforecast_power_w", None, None, true)
                .unwrap();
            assert_eq!(series.values.as_floats(), [2.0, 3.0]);
            assert_eq!(series.index[1] - series.index[0], 1_800_000_000);
        })
    });
    assert_eq!(updates, [(false, false)]);
}

#[test]
fn query_validation_and_provider_flags() {
    let updates = run(&json!([]), |state| {
        for flag in [
            "fill_method=none",
            "resample_method=median",
            "processing=smooth",
            "boundary=loose",
            "align_to_interval=2",
            "dropna=maybe",
        ] {
            let path = format!("/v1/prediction/series?key=x&{flag}");
            assert_eq!(request(state, "GET", &path, "").status, 422, "{flag}");
        }
        // All 34 providers receive force_enable, with no change to the selection.
        let ids = state
            .prediction
            .provider_ids()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        for id in &ids {
            state
                .prediction
                .set_updater(id, |u| {
                    assert!(!u.force_update);
                    u.base.update_datetime = u.inputs.start.cloned();
                    Ok(())
                })
                .unwrap();
        }
        let path = "/v1/prediction/update?force_enable=on&force_update=no";
        assert_eq!(request(state, "POST", path, "").status, 200);
        assert!(
            state
                .prediction
                .enabled_provider_ids(state.config)
                .is_empty()
        );
        for id in &ids {
            assert!(
                state
                    .prediction
                    .provider_by_id(id)
                    .unwrap()
                    .update_datetime
                    .is_some()
            );
        }
    });
    assert_eq!(updates, [(true, false)]);
}

#[test]
fn invalid_measurement_clears_previous_meter_before_conversion() {
    let updates = run(&json!([]), |state| {
        let body =
            |rows: Json| json!({"hours":48,"year_energy":3500,"measured_data":rows}).to_string();
        let valid = body(json!([
            {"time":"2026-09-16T10:00:00Z","Last":"0.4"},
            {"time":"2026-09-16T09:00:00Z","Last":1},
            {"time":"2026-09-16T12:00:00+02:00","Last":0.75}
        ]));
        assert_eq!(request(state, "POST", "/gesamtlast", &valid).status, 200);
        let meter = |state: &mut State<'_>| {
            state
                .measurement
                .sequence
                .key_to_raw_series("gesamtlast_emr", None, None, true)
                .unwrap()
                .values
                .as_floats()
        };
        assert_eq!(meter(state), [0.0, 1.0, 1.75]);
        let bad = body(json!([{"time":"2026-09-16T10:00:00Z","Last":null}]));
        let result = request(state, "POST", "/gesamtlast", &bad);
        assert_eq!(result.status, 400);
        assert!(String::from_utf8_lossy(&result.body).contains("NoneType"));
        assert!(meter(state).is_empty());
        let missing = request(state, "POST", "/gesamtlast", &body(json!([{}])));
        assert_eq!(missing.status, 404);
        assert_eq!(
            serde_json::from_slice::<Json>(&missing.body).unwrap()["detail"],
            "'time'"
        );
    });
    assert_eq!(updates, [(false, true)]);
}

#[test]
fn legacy_horizon_uses_two_local_days_across_dst() {
    use eos_time::{
        context::{Clock, Context, Environ},
        tzdb::TzSource,
    };
    for (date, hours) in [("2026-03-29T08:00:00Z", 47), ("2026-10-25T08:00:00Z", 49)] {
        let now = instant_us(&parse_datetime(date).unwrap()).unwrap();
        let context = Context::new(
            TzSource::Bundled,
            Environ::tz("Europe/Berlin"),
            Clock::Frozen(now),
        );
        with_context(context, || {
            run(&json!([]), |state| {
                let output = request(state, "GET", "/gesamtlast_simple?year_energy=3200000", "");
                assert_eq!(output.status, 200);
                assert_eq!(
                    serde_json::from_slice::<Vec<f64>>(&output.body)
                        .unwrap()
                        .len(),
                    hours
                );
                assert_eq!(
                    state
                        .config
                        .get_nested_value("load/loadakkudoktor/loadakkudoktor_year_energy_kwh")
                        .unwrap()
                        .str(),
                    "3200.0"
                );
            })
        });
    }
}

#[test]
fn raw_date_time_keeps_zone_and_resampling_uses_epoch_microseconds() {
    let now = instant_us(&parse_datetime("2026-09-16T08:20:30Z").unwrap()).unwrap();
    with_context(Pins::new(now).context(), || {
        run(&json!([]), |state| {
            state
                .config
                .set_nested_value("pvforecast/provider", &"PVForecastImport".into())
                .unwrap();
            let imported = request(
                state,
                "PUT",
                "/v1/prediction/import/PVForecastImport",
                r#"{"pvforecast_ac_power":[1,2,3]}"#,
            );
            assert_eq!(imported.status, 200);
            let mut get = |path: &str| {
                let target = format!("/v1/prediction/{path}&end_datetime=2026-09-16T11:00:00Z");
                let response = request(state, "GET", &target, "");
                assert_eq!(
                    response.status,
                    200,
                    "{}",
                    String::from_utf8_lossy(&response.body)
                );
                serde_json::from_slice::<Json>(&response.body).unwrap()
            };
            let raw = get("series?key=date_time");
            assert_eq!(raw["dtype"], "datetime64[us, UTC]");
            assert_eq!(raw["data"]["2026-09-16T08:00:00Z"], "2026-09-16T08:00:00Z");
            let sampled = get("series?key=date_time&processing=resampled");
            assert_eq!(sampled["dtype"], "float64");
            assert_eq!(sampled["data"]["2026-09-16T08:00:00Z"], 1789545600000000.0);
            let list = get("list?key=date_time");
            assert_eq!(
                list,
                json!([1789545600000000.0, 1789549200000000.0, 1789552800000000.0])
            );
            let frame = get("dataframe?keys=date_time&keys=pvforecast_ac_power");
            assert_eq!(
                frame["data"]["2026-09-16T11:00:00+02:00"],
                json!({"date_time":1789549200000000.0,"pvforecast_ac_power":2.0})
            );
            state
                .config
                .set_nested_value("prediction/hours", &Value::None)
                .unwrap();
            state
                .config
                .set_nested_value("load/provider", &"LoadImport".into())
                .unwrap();
            assert_eq!(
                request(
                    state,
                    "PUT",
                    "/v1/prediction/import/LoadImport",
                    r#"{"loadforecast_power_w":[1,2]}"#
                )
                .status,
                200
            );
            let inferred = request(state, "GET", "/v1/prediction/dataframe?keys=date_time", "");
            assert_eq!(inferred.status, 200);
            let inferred: Json = serde_json::from_slice(&inferred.body).unwrap();
            assert_eq!(
                inferred["data"]["2026-09-16T12:00:00+02:00"]["date_time"],
                1789549200000000.0
            );
        })
    });
}

#[test]
fn import_limits_reject_expansion_before_changing_provider() {
    run(&json!([]), |state| {
        let path = "/v1/prediction/import/LoadImport?force_enable=true";
        let nested = format!("{}0{}", "[".repeat(65), "]".repeat(65));
        let long = format!("[{}0]", "0,".repeat(250_000));
        let columns = (0..4097)
            .map(|i| (format!("c{i}"), Json::Null))
            .collect::<serde_json::Map<_, _>>();
        let wide = json!({"data":{"2026-09-16T08:00:00Z":columns}}).to_string();
        for input in [nested, long, wide] {
            assert_eq!(request(state, "PUT", path, &input).status, 413);
        }
        let provider = state.prediction.provider_by_id("LoadImport").unwrap();
        assert!(provider.update_datetime.is_none());
        assert!(provider.sequence.records().unwrap().is_empty());
        let ordinary = json!({"note": "[\"".repeat(70), "loadforecast_power_w":[1,2]}).to_string();
        assert_eq!(request(state, "PUT", path, &ordinary).status, 200);
        // A year of seconds is beyond the slots of a resampled series.
        state
            .config
            .set_nested_value("load/provider", &"LoadImport".into())
            .unwrap();
        let year = "start_datetime=2026-01-01&end_datetime=2027-01-01&interval=1%20second";
        for read in [
            "series?processing=resampled&key",
            "list?key",
            "dataframe?keys",
        ] {
            let target = format!("/v1/prediction/{read}=loadforecast_power_w&{year}");
            let refused = request(state, "GET", &target, "");
            assert_eq!(refused.status, 400, "{read}");
            let body = String::from_utf8_lossy(&refused.body);
            assert!(body.contains("the port computes at most"), "{body}");
        }
    });
}
