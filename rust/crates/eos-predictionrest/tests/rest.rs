//! Frozen REST replays and side effects for the forecast routes of server/eos.py.

#[path = "../../eos-config/tests/support/mod.rs"]
mod config;
mod support;

use base64::Engine;
use config::World;
use eos_config::base::attr;
use eos_coremodel::pyjson;
use eos_data::{
    measurement::Measurement,
    series::{Column, Series},
    timestamp::{datetime_in, datetime_utc, instant_us, parse_datetime},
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
use eos_pydantic::{
    serialize::{DumpOptions, model_dump_json_mode},
    value::{Dict, Value},
};
use eos_time::context::with_context;
use serde_json::{Value as Json, json};
use std::path::Path;
use support::{Call, Worker, databases};

fn body(value: &Json) -> Vec<u8> {
    if let Some(text) = value["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    let binary = base64::engine::general_purpose::STANDARD
        .decode(value["zlib"].as_str().unwrap())
        .unwrap();
    miniz_oxide::inflate::decompress_to_vec_zlib(&binary).unwrap()
}

fn call(id: &str, force_enable: bool, force_update: bool) -> Call {
    (id.into(), force_enable, force_update)
}

/// The update of a deprecated endpoint: its own provider, whatever is configured.
fn legacy(id: &str) -> Call {
    call(id, true, true)
}

fn run(fixtures: &Json, test: impl FnOnce(&mut State<'_>)) -> Vec<Call> {
    run_worker(fixtures, false, test)
}

fn run_worker(fixtures: &Json, fail_run: bool, test: impl FnOnce(&mut State<'_>)) -> Vec<Call> {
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

/// `TestProviderRequirements`: a new provider needs a decision on what it requires.
#[test]
fn every_provider_is_in_the_readiness_table() {
    use std::collections::BTreeSet;
    // Presence is optional and needs no setup.
    const NOT_CHECKED: &str = "PresenceHistory";
    run(&json!([]), |state| {
        let table = eos_config::readiness::PROVIDER_REQUIREMENTS;
        let listed: BTreeSet<_> = table
            .iter()
            .flat_map(|(_, providers)| providers.iter().map(|(id, _)| *id))
            .collect();
        let mut registered: BTreeSet<_> = state.prediction.provider_ids().into_iter().collect();
        assert!(registered.remove(NOT_CHECKED));
        assert_eq!(registered, listed);

        // The adapters have checks of their own, the database is no setup.
        let settings = state.config.scoped(|| {
            model_dump_json_mode(state.config.instance(), &DumpOptions::default()).unwrap()
        });
        let mut sections = BTreeSet::new();
        for (section, _) in &state.config.classes().sections {
            let Some(Value::List(ids)) = attr(attr(&settings, section).unwrap(), "providers")
            else {
                continue;
            };
            if ["adapter", "database"].contains(&section.as_str()) {
                continue;
            }
            sections.insert(section.as_str());
            let (_, providers) = table.iter().find(|(name, _)| name == section).unwrap();
            let offered: BTreeSet<_> = ids.iter().map(Value::str).collect();
            let listed: BTreeSet<_> = providers.iter().map(|(id, _)| (*id).to_owned()).collect();
            assert_eq!(offered, listed, "{section}");
            // A renamed setting must not drop out of the checks.
            for name in providers.iter().flat_map(|(_, names)| *names) {
                let mut value = &settings;
                for part in name.split('.') {
                    value = attr(value, part).unwrap_or_else(|| panic!("{name}: no {part}"));
                }
            }
        }
        assert_eq!(sections, table.iter().map(|(name, _)| *name).collect());
    });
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

fn replay(name: &str, count: usize) -> Vec<Call> {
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
                        let expected: Json =
                            serde_json::from_slice(&body(&exchange["response"]["body"])).unwrap();
                        let provider = state.config.get_nested_value("elecprice/provider").unwrap();
                        assert_eq!(expected["provider"].as_str(), provider.as_str_like());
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
                        state
                            .measurement
                            .reconfigure(
                                state.config.section("measurement").unwrap(),
                                &[],
                                state.measurement.sequence.settings.clone(),
                            )
                            .unwrap();
                    }
                    continue;
                }
                if target == "/v1/admin/database/save" {
                    state.prediction.save().unwrap();
                    continue;
                }
                if target.starts_with("/v1/measurement/series") {
                    if exchange["response"]["status"] == 404 {
                        let keys = state.measurement.sequence.record_keys();
                        assert!(!keys.iter().any(|key| key == "gesamtlast_emr"));
                        continue;
                    }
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
    assert_eq!(
        replay("a/prediction", 12),
        [
            call("", false, false),
            call("PVForecastAkkudoktor", false, false)
        ]
    );
}

#[test]
fn validation() {
    assert!(replay("b/prediction", 16).is_empty());
    assert!(replay("b/legacy", 12).is_empty());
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
        replay("d/update", 24),
        [
            call("", false, false),
            call("", false, false),
            call("", false, true),
            call("ElecPriceAkkudoktor", false, true),
            call("PVForecastAkkudoktor", false, false)
        ]
    );
    assert_eq!(
        replay("d/update_pv", 9),
        [false, true].map(|force| call("PVForecastAkkudoktor", false, force))
    );
    assert_eq!(replay("d/update_failure", 6).len(), 5);
}

#[test]
fn legacy_offline() {
    assert_eq!(
        replay("a/legacy", 4),
        [
            legacy("ElecPriceAkkudoktor"),
            legacy("PVForecastAkkudoktor")
        ]
    );
}

#[test]
fn legacy_load() {
    assert!(replay("f/load", 6).is_empty());
}

#[test]
fn legacy_remote_forecasts() {
    let price = || legacy("ElecPriceAkkudoktor");
    assert_eq!(
        replay("f/strompreis", 3),
        [price(), price(), legacy("ElecFeeFixed"), price()]
    );
    assert_eq!(
        replay("f/pvforecast", 2),
        ["PVForecastAkkudoktor"; 2].map(legacy)
    );
}

#[test]
fn a_failing_ems_is_an_unexpected_error() {
    let calls = run_worker(&json!([]), true, |state| {
        for (method, path) in [
            ("GET", "/pvforecast"),
            ("GET", "/strompreis"),
            ("POST", "/v1/prediction/update"),
            ("POST", "/v1/prediction/update/LoadVrm"),
        ] {
            let result = request(state, method, path, "");
            assert_eq!(result.status, 500, "{path}");
            assert!(!String::from_utf8_lossy(&result.body).contains("EMS unavailable"));
        }
    });
    assert_eq!(
        calls,
        [
            legacy("PVForecastAkkudoktor"),
            legacy("ElecPriceAkkudoktor"),
            call("", false, false),
            call("LoadVrm", false, false)
        ]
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
fn forced_import_only_stamps_success_and_a_named_update_leaves_the_others() {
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
            assert_eq!(series.values.as_floats(), [1.0, 2.0, 3.0]);
            assert_eq!(series.index[1] - series.index[0], 1_800_000_000);
        })
    });
    assert_eq!(updates, [call("PVForecastImport", false, false)]);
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
    assert_eq!(updates, [call("", true, false)]);
}

#[test]
fn legacy_hours_are_48_from_midnight_of_the_location() {
    use eos_time::{
        context::{Clock, Context, Environ},
        tzdb::TzSource,
    };
    for date in [
        "2026-03-28T23:30:00Z",
        "2026-10-24T22:30:00Z",
        "2026-09-16T08:00:00Z",
    ] {
        let now = instant_us(&parse_datetime(date).unwrap()).unwrap();
        let zone = "Europe/Berlin";
        let start = datetime_in(now, zone).unwrap().start_of("day").unwrap();
        let start = instant_us(&start).unwrap();
        // The zone of the process does not count.
        let context = Context::new(
            TzSource::Bundled,
            Environ::tz("America/New_York"),
            Clock::Frozen(now),
        );
        with_context(context, || {
            run(&json!([]), |state| {
                let sequence = &mut state
                    .prediction
                    .provider_by_id("ElecPriceAkkudoktor")
                    .unwrap()
                    .sequence;
                let index: Vec<i64> = (0..48).map(|i| start + i * 3_600_000_000).collect();
                let values: Vec<f64> = (0..48).map(f64::from).collect();
                for key in ["elecprice_marketprice_raw_wh", "elecprice_marketprice_wh"] {
                    let series = Series::new(None, index.clone(), Column::Float(values.clone()));
                    sequence.key_from_series(key, &series).unwrap();
                }
                // The update fails without a network, the former prices stay.
                let prices = request(state, "GET", "/strompreis", "");
                assert_eq!(
                    serde_json::from_slice::<Vec<f64>>(&prices.body).unwrap(),
                    values,
                    "{date}"
                );
                let load = request(state, "GET", "/gesamtlast_simple?year_energy=3200000", "");
                let load: Vec<f64> = serde_json::from_slice(&load.body).unwrap();
                assert_eq!(load.len(), 48, "{date}");
                assert!(
                    state
                        .prediction
                        .enabled_provider_ids(state.config)
                        .is_empty(),
                    "the configuration stays"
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
