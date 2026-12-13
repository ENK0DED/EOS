//! Run the recorded requests with the REST recorder's clocks and instruction IDs.
//! Only the EMS representations belong to this crate. The HTTP envelope, the
//! backwards-compatible GENETIC conversion and PDF rendering live elsewhere.
use super::super::{PlanningRun, Provider, RequestSettings, StepClock};
use super::{Json, Py, Store, appliances, devices, model_validate_json, profiles};
use base64::Engine;
use eos_optimization::{
    grid::GridSizes,
    planner::warm_start_of,
    request::{PlanningRequest, plan_request},
    requestmodel::{RunInputs, energy_management_run_request},
    solution::json_dump,
    thermal::ThermalResolver,
};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    datetime::DateTime,
    datetimeutil::{Formatted, Input, to_datetime},
    tzdb::TzSource,
};
use sha2::{Digest, Sha256};

fn date(iso: &str) -> DateTime {
    let Formatted::Value(observation) = to_datetime(
        &Input::Str(iso.into()),
        &Input::Bool(false),
        &Input::Str("Europe/Berlin".into()),
        false,
        false,
    )
    .unwrap() else {
        panic!()
    };
    observation
}
fn response(x: &Json) -> Json {
    let b = &x["response"]["body"];
    if let Some(text) = b["text"].as_str() {
        return serde_json::from_str(text).unwrap();
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b["zlib"].as_str().unwrap())
        .unwrap();
    serde_json::from_slice(&miniz_oxide::inflate::decompress_to_vec_zlib(&bytes).unwrap()).unwrap()
}
fn json(v: &Py) -> Json {
    serde_json::from_str(&eos_coremodel::pyjson::dumps(v, &Default::default()).unwrap()).unwrap()
}
fn compare(path: &str, a: &Json, b: &Json) {
    match (a, b) {
        (Json::Object(l), Json::Object(r)) => {
            assert_eq!(
                l.keys().collect::<Vec<_>>(),
                r.keys().collect::<Vec<_>>(),
                "{path}"
            );
            for (key, value) in l {
                compare(&format!("{path}/{key}"), value, &r[key]);
            }
        }
        (Json::Array(l), Json::Array(r)) => {
            assert_eq!(l.len(), r.len(), "{path}");
            for (i, (v, w)) in l.iter().zip(r).enumerate() {
                compare(&format!("{path}/{i}"), v, w);
            }
        }
        _ => assert_eq!(a, b, "{path}"),
    }
}
fn inputs(text: &str, compat: bool) -> RunInputs {
    let mut body: Json = serde_json::from_str(text).unwrap();
    if compat {
        let f = body["forecasts"].as_object_mut().unwrap();
        for (old, new) in [
            ("pv_prognose_wh", "pv_forecast_wh"),
            ("gesamtlast", "total_load"),
            ("strompreis_euro_pro_wh", "electricity_price_per_wh"),
            ("einspeiseverguetung_euro_pro_wh", "feed_in_tariff_per_wh"),
        ] {
            if let Some(v) = f.remove(old) {
                f.insert(new.to_owned(), v);
            }
        }
    }
    RunInputs::from_model(
        &model_validate_json(energy_management_run_request(), &body.to_string(), None).unwrap(),
    )
    .unwrap()
}

fn run(trace: &Json) {
    let mut observation = date(trace["setup"]["now"].as_str().unwrap());
    let exchanges = trace["exchanges"].as_array().unwrap();
    let c: Json =
        serde_json::from_str(exchanges[0]["request"]["body"]["text"].as_str().unwrap()).unwrap();
    let o = &c["optimization"];
    let sizes = GridSizes {
        interval_seconds: o["interval_sec"].as_i64().unwrap(),
        horizon_hours: o["horizon_hours"].as_i64().unwrap(),
        tail_horizon_hours: o["tail_horizon_hours"].as_i64().unwrap(),
        prediction_hours: c["prediction"]["hours"].as_i64(),
    };
    let d = &c["devices"];
    let grid = &d["grid_connection"];
    let settings = RequestSettings {
        terminal_value_mode: o["terminal_value_mode"].as_str().unwrap().into(),
        import_limit_w: grid["import_limit_w"].as_f64(),
        export_limit_w: grid["export_limit_w"].as_f64(),
        import_limit_penalty_eur_per_kwh: grid["import_limit_penalty_eur_per_kwh"]
            .as_f64()
            .unwrap_or(10.0),
        ..Default::default()
    };
    let apps = appliances(d);
    let devices = devices(d, &apps, &profiles()).unwrap();
    let mut provider = Provider {
        origin: 0,
        step: 3600,
        series: vec![],
        updates: 0,
    };
    let mut history = Store::default();
    let mut previous = None;
    let (mut plan, mut native, mut generic, mut thermal) =
        (Json::Null, Json::Null, Json::Null, Json::Null);
    for x in exchanges {
        let r = &x["request"];
        let target = r["target"].as_str().unwrap();
        let text = r["body"]["text"].as_str().unwrap_or_default();
        let label = x["label"].as_str().unwrap();
        match target {
            "/__parity/clock" => {
                observation = date(
                    serde_json::from_str::<Json>(text).unwrap()["now"]
                        .as_str()
                        .unwrap(),
                )
            }
            t if t.starts_with("/v1/prediction/import/") => {
                let records: Json = serde_json::from_str(text).unwrap();
                for (key, values) in records.as_object().unwrap() {
                    provider
                        .series
                        .push((key.clone(), serde_json::from_value(values.clone()).unwrap()));
                }
            }
            t if t.starts_with("/v1/measurement/value?") => {
                let mut query = t
                    .split_once('?')
                    .unwrap()
                    .1
                    .split('&')
                    .map(|pair| pair.split_once('=').unwrap().1);
                let at = date(query.next().unwrap());
                provider.origin = at.timestamp().unwrap() as i64;
                let key = query.next().unwrap();
                history.0.insert(
                    key.into(),
                    vec![(at, Some(query.next().unwrap().parse().unwrap()))],
                );
                history.0.insert("bat2-soc-factor".into(), vec![]);
            }
            "/v1/optimize" if x["response"]["status"] == 503 => continue,
            "/v1/energy-management/run" | "/v1/optimize" => {
                let compat = target == "/v1/optimize";
                let input = inputs(text, compat);
                let minute = i64::from(observation.n.minute) * 60 / sizes.interval_seconds
                    * sizes.interval_seconds
                    / 60;
                let start = observation
                    .at(i64::from(observation.n.hour), minute, 0, 0)
                    .unwrap();
                let req = PlanningRequest {
                    settings: &settings,
                    sizes: &sizes,
                    start: &start,
                    observation: &observation,
                    supplied: &input.forecasts,
                    devices: &devices,
                    observations: &input.observations,
                    max_age_seconds: 300,
                    measurements: &history,
                    thermal: ThermalResolver {
                        sources: &[],
                        zones: &Default::default(),
                        blocks: &input.blocks,
                        age: 600,
                        allow_provisional: false,
                        data: None,
                    },
                };
                let ctx = Context::new(
                    TzSource::Bundled,
                    Environ::tz("UTC"),
                    Clock::Frozen((observation.timestamp().unwrap() * 1e6).round_ties_even() as i64),
                );
                let result = with_context(ctx, || {
                    plan_request(
                        &req,
                        &mut provider,
                        PlanningRun {
                            previous: previous.as_ref(),
                            changed_devices: &input.changed_devices,
                            plan_ttl_seconds: 1800,
                            clock: Some(&mut StepClock::new(0.0, 0.0)),
                        },
                        &mut vec![],
                    )
                });
                if x["response"]["status"] == 422 {
                    assert_eq!(
                        result.err().unwrap().message,
                        response(x)["detail"],
                        "{label}"
                    );
                    continue;
                }
                let outcome = result.unwrap();
                previous = Some(warm_start_of(&outcome.task, &outcome.plan));
                plan = json(&json_dump(&outcome.energy_management_plan).unwrap());
                native = json(&json_dump(&outcome.solution).unwrap());
                generic = json(&outcome.optimization_solution.as_json().unwrap());
                thermal = Json::Array(
                    outcome
                        .thermal_plans
                        .iter()
                        .map(|plan| json(&json_dump(plan).unwrap()))
                        .collect(),
                );
                if !compat {
                    compare(label, &plan, &response(x));
                }
            }
            "/v1/energy-management/plan" => compare(label, &plan, &response(x)),
            "/v1/energy-management/optimization/solution" => compare(label, &generic, &response(x)),
            "/v1/energy-management/optimization/solution/OHMRAKEL42" => {
                compare(label, &native, &response(x))
            }
            "/v1/energy-management/thermal-plan" => compare(label, &thermal, &response(x)),
            t if t.starts_with("/optimize?") => break,
            _ => {}
        }
    }
    assert!(previous.is_some());
}
fn replay(text: &str) {
    let mut n = 0;
    eos_emplan::emplan::ids::with_uuid_source(
        Box::new(move || {
            n += 1;
            let mut digest = Sha256::digest(format!("eos-parity/plan-instruction/{n}").as_bytes());
            digest[6] = (digest[6] & 15) | 64;
            digest[8] = (digest[8] & 63) | 128;
            let hex = format!("{digest:x}");
            format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            )
        }),
        || run(&serde_json::from_str(text).unwrap()),
    );
}
#[test]
fn hourly() {
    replay(include_str!(
        "../../../../../../parity/rest/golden/e/run.json"
    ));
}
#[test]
fn sequence() {
    replay(include_str!(
        "../../../../../../parity/rest/golden/e/sequence.json"
    ));
}
#[test]
fn configured() {
    replay(include_str!(
        "../../../../../../parity/rest/golden/e/configured.json"
    ));
}
#[test]
fn compatibility() {
    replay(include_str!(
        "../../../../../../parity/rest/golden/e/compatibility.json"
    ));
}

#[test]
fn example_configurations() -> Result<(), eos_parity::Error> {
    use super::super::{context, outcome_value, task_value, with_counted_uuids};
    use eos_parity::{Case, Report, Value};
    let mut report = Report::new();
    for call in &Case::load("optimization/devices/example")?.calls {
        let _ = call.aliases();
        let (ctx, _files) = context(call)?;
        let result = with_context(ctx, || {
            with_counted_uuids(|| -> Result<_, eos_parity::Error> {
                let grid = super::grid(call)?;
                let doc = serde_json::from_str(call.arg("document")?.as_str()?).unwrap();
                let apps = appliances(&doc);
                let devices = devices(&doc, &apps, &profiles()).unwrap();
                let input = inputs(call.arg("request")?.as_str()?, false);
                let req = PlanningRequest {
                    settings: &RequestSettings::default(),
                    sizes: &GridSizes {
                        interval_seconds: 3600,
                        horizon_hours: 24,
                        tail_horizon_hours: 0,
                        prediction_hours: Some(48),
                    },
                    start: &grid.start,
                    observation: &grid.observation,
                    supplied: &input.forecasts,
                    devices: &devices,
                    observations: &input.observations,
                    max_age_seconds: 600,
                    measurements: &Store::default(),
                    thermal: ThermalResolver {
                        sources: &[],
                        zones: &Default::default(),
                        blocks: &input.blocks,
                        age: 600,
                        allow_provisional: false,
                        data: None,
                    },
                };
                let mut provider = Provider {
                    origin: 0,
                    step: 3600,
                    series: vec![],
                    updates: 0,
                };
                let out = plan_request(
                    &req,
                    &mut provider,
                    PlanningRun {
                        previous: None,
                        changed_devices: &[],
                        plan_ttl_seconds: 1800,
                        clock: Some(&mut StepClock::new(0.0, 0.001)),
                    },
                    &mut vec![],
                )
                .unwrap();
                let mut result = task_value(&out.task);
                if let Value::Map(m) = &mut result {
                    m.insert("outcome", outcome_value(&out)?.unwrap());
                }
                Ok(result)
            })
        })?;
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

fn validation(text: &str, kind: &str, loc: Json) {
    let Err(eos_pydantic::model::Error::Validation(error)) =
        model_validate_json(energy_management_run_request(), text, None)
    else {
        panic!("expected validation error for {text}")
    };
    let items: Json = serde_json::from_str(&error.json().unwrap()).unwrap();
    assert_eq!(items[0]["type"], kind, "{text}");
    assert_eq!(items[0]["loc"], loc);
}
#[test]
fn run_validation() {
    use serde_json::json;
    let b: Json = serde_json::from_str(include_str!(
        "../../../../../../parity/rest/golden/b/energy_management.json"
    ))
    .unwrap();
    for (label, kind, loc) in [
        (
            "run: extra field",
            "extra_forbidden",
            json!(["parity_extra"]),
        ),
        ("run: wrong type", "dict_type", json!(["soc"])),
        (
            "run with a wrong forecast",
            "float_parsing",
            json!(["forecasts", "pv_forecast_wh", 0]),
        ),
    ] {
        let x = b["exchanges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["label"] == label)
            .unwrap();
        assert_eq!(x["response"]["status"], 422);
        validation(x["request"]["body"]["text"].as_str().unwrap(), kind, loc);
    }
    validation(
        r#"{"soc":{"bat":-1}}"#,
        "greater_than_equal",
        json!(["soc", "bat"]),
    );
    validation(
        r#"{"soc":{"ev":105}}"#,
        "less_than_equal",
        json!(["soc", "ev"]),
    );
    validation(r#"{"forecasts":null}"#, "model_type", json!(["forecasts"]));
    validation(
        r#"{"heat_source_blocks":{"hp":[{}]}}"#,
        "missing",
        json!(["heat_source_blocks", "hp", 0, "start"]),
    );
    validation(
        r#"{"absences":[{"start":"2026-09-16T08:00:00Z","end":"2026-09-16T07:00:00Z"}]}"#,
        "value_error",
        json!(["absences", 0]),
    );
    let valid = inputs(
        r#"{"absences":[{"start":"2026-09-16T08:00:00Z"}],"heat_source_blocks":{"hp":[{"start":"2026-09-16T08:15:00Z","end":"2026-09-16T08:45:00Z"}]}}"#,
        false,
    );
    assert_eq!(valid.absences.len(), 1);
    assert_eq!(valid.blocks["hp"].len(), 1);
}
