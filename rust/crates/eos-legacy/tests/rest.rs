//! Replay Python REST bodies against the planner and compatibility state, without HTTP.
use eos_devsettings::{
    common::instance, devicemeasurement::MeasurementSource, profileadapter::EosProfileStore,
};
use eos_legacy::{Compatibility, Legacy, configured_request, hourly_request};
use eos_optimization::{
    devices::devices_common_settings,
    forecast::{PredictionSource, RawSeries},
    grid::{GridSizes, build_time_grid},
    planner::{PlanningRun, run_planning},
    request::{RequestSettings, forecasts, planning_task},
    requestdevices::{DeviceResolver, Devices, Measurements, Reading},
    solution::PlanningOutcome,
};
use eos_profile::profilestore::ProfileStore;
use eos_pydantic::{model::model_validate_json, value::Value};
use eos_time::{
    datetime::DateTime,
    datetimeutil::{Formatted, Input, to_datetime},
};
use serde_json::{Value as Json, json};
use std::{path::Path, sync::Arc};

const HOURLY: &str = include_str!("../../../../parity/rest/golden/f/optimize.json");
const CONFIGURED: &str = include_str!("../../../../parity/rest/golden/e/compatibility.json");
const ERRORS: &str = include_str!("../../../../parity/rest/golden/b/energy_management.json");
fn date(iso: &str) -> DateTime {
    let Formatted::Value(dt) = to_datetime(
        &Input::Str(iso.into()),
        &Input::Bool(false),
        &Input::Str("Europe/Berlin".into()),
        false,
        false,
    )
    .unwrap() else {
        panic!()
    };
    dt
}
fn wire(v: &Value) -> Json {
    serde_json::from_str(&eos_coremodel::pyjson::dumps(v, &Default::default()).unwrap()).unwrap()
}
fn compare(path: &str, actual: &Json, expected: &Json) {
    match (actual, expected) {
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
        _ => assert_eq!(actual, expected, "{path}"),
    }
}
fn request(x: &Json) -> &str {
    x["request"]["body"]["text"].as_str().unwrap()
}
fn response(x: &Json) -> &str {
    x["response"]["body"]["text"].as_str().unwrap()
}
fn check(actual: &Value, x: &Json) {
    compare(
        x["label"].as_str().unwrap(),
        &wire(actual),
        &serde_json::from_str(response(x)).unwrap(),
    )
}
fn hourly(input: &str) -> Value {
    model_validate_json(hourly_request(), input, None).unwrap()
}

#[test]
fn hourly_replay() {
    let case: Json = serde_json::from_str(HOURLY).unwrap();
    let now = date(case["setup"]["now"].as_str().unwrap());
    let mut legacy = Legacy::default();
    assert!(legacy.genetic0().unwrap().is_none());
    assert!(legacy.hourly_pdf().is_none());
    for x in case["exchanges"].as_array().unwrap() {
        let path = x["request"]["target"].as_str().unwrap();
        match path {
            "/visualization_results.pdf" => {
                assert_eq!(legacy.hourly_pdf().unwrap(), response(x).as_bytes())
            }
            "/v1/energy-management/optimization/solution/GENETIC0" => {
                check(legacy.genetic0().unwrap().unwrap(), x)
            }
            _ => {
                let hour = path
                    .split_once("start_hour=")
                    .map(|(_, q)| q.split('&').next().unwrap().parse().unwrap());
                let answer = legacy
                    .optimize_hourly(&hourly(request(x)), &now, hour)
                    .unwrap();
                check(&answer, x);
            }
        }
    }
    assert!(legacy.genetic().unwrap().is_none());
    assert!(legacy.configured_pdf().is_none());
}

#[test]
fn hourly_error_preserves_snapshot() {
    let case: Json = serde_json::from_str(ERRORS).unwrap();
    let now = date(case["setup"]["now"].as_str().unwrap());
    let mut legacy = Legacy::default();
    for x in case["exchanges"].as_array().unwrap() {
        match x["label"].as_str().unwrap() {
            "hourly with start hour 23" | "hourly with a valid ngen" => {
                let hour = x["request"]["target"]
                    .as_str()
                    .unwrap()
                    .ends_with("=23")
                    .then_some(23);
                check(
                    &legacy
                        .optimize_hourly(&hourly(request(x)), &now, hour)
                        .unwrap(),
                    x,
                );
            }
            "hourly with a device id twice" => {
                let before = legacy.hourly_pdf().unwrap().to_vec();
                let last = wire(legacy.genetic0().unwrap().unwrap());
                let e = legacy
                    .optimize_hourly(&hourly(request(x)), &now, None)
                    .unwrap_err();
                assert_eq!(
                    serde_json::from_str::<Json>(response(x)).unwrap()["detail"],
                    e.message
                );
                assert_eq!(legacy.hourly_pdf().unwrap(), before);
                assert_eq!(wire(legacy.genetic0().unwrap().unwrap()), last);
            }
            "hourly: extra field" | "hourly: missing field" | "hourly: wrong type" => {
                assert!(model_validate_json(hourly_request(), request(x), None).is_err())
            }
            "configured run: extra field" | "configured run: wrong type" => {
                assert!(model_validate_json(configured_request(), request(x), None).is_err())
            }
            _ => {}
        }
    }
}

struct Empty;
impl MeasurementSource for Empty {
    fn key_to_value(&self, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}
impl Measurements for Empty {
    fn history(
        &self,
        _: &str,
        _: &DateTime,
        _: &DateTime,
    ) -> eos_optimization::Result<Vec<Reading>> {
        Ok(vec![])
    }
}
fn plan(
    case: &Json,
    input: &str,
) -> eos_optimization::Result<(PlanningOutcome<'static>, Compatibility)> {
    let c: Json = serde_json::from_str(request(&case["exchanges"][0])).unwrap();
    let o = &c["optimization"];
    let sizes = GridSizes {
        interval_seconds: o["interval_sec"].as_i64().unwrap(),
        horizon_hours: o["horizon_hours"].as_i64().unwrap(),
        tail_horizon_hours: o["tail_horizon_hours"].as_i64().unwrap(),
        prediction_hours: c["prediction"]["hours"].as_i64(),
    };
    let settings = RequestSettings {
        terminal_value_mode: o["terminal_value_mode"].as_str().unwrap().to_owned(),
        ..Default::default()
    };
    let observation = date(case["setup"]["now"].as_str().unwrap());
    let grid = build_time_grid(&sizes, &observation.start_of("hour")?, &observation)?;
    let (inputs, compat) =
        Compatibility::from_model(&model_validate_json(configured_request(), input, None)?)?;
    let forecasts = forecasts(&grid, &mut Empty, &inputs.forecasts)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos");
    let profiles = Arc::new(EosProfileStore::new(Arc::new(ProfileStore::new(
        root.join("absent"),
        root,
    ))));
    let class = devices_common_settings(profiles.clone(), profiles.clone(), Arc::new(|_| {}));
    let m = model_validate_json(&class, &c["devices"].to_string(), None)?;
    let mut devices =
        Devices::from_settings(instance(&m).unwrap(), profiles.clone(), profiles, &[])?;
    for b in &mut devices.batteries {
        b.search.adapter_supports_discharge_limit = false;
    }
    let resolved = DeviceResolver {
        grid: &grid,
        runtime: &inputs.observations,
        measurements: &Empty,
        max_age_seconds: 300,
        prices: Some(&forecasts.price_per_wh),
        log: &mut vec![],
    }
    .resolve(&devices, &[])?;
    let task = planning_task(grid, forecasts, resolved, vec![], vec![], &settings)?;
    let outcome = run_planning(
        task,
        PlanningRun {
            previous: None,
            changed_devices: &[],
            plan_ttl_seconds: 1800,
            clock: None,
        },
    )?;
    Ok((outcome, compat))
}
#[test]
fn configured_replay_and_publication() {
    let case: Json = serde_json::from_str(CONFIGURED).unwrap();
    let mut legacy = Legacy::default();
    let (mut o, c) = plan(&case, request(&case["exchanges"][1])).unwrap();
    legacy.before_publish(&o, Some(&c)).unwrap();
    for x in case["exchanges"].as_array().unwrap() {
        match x["label"].as_str().unwrap() {
            "optimize" | "after optimize: genetic" | "after the failed optimize: genetic" => {
                check(legacy.genetic().unwrap().unwrap(), x)
            }
            "after optimize: genetic0" | "after the failed optimize: genetic0" => {
                check(legacy.genetic0().unwrap().unwrap(), x)
            }
            "after optimize: genetic pdf" | "after the failed optimize: genetic pdf" => {
                assert_eq!(legacy.configured_pdf().unwrap(), response(x).as_bytes())
            }
            "optimize with too short forecasts" => {
                let e = plan(&case, request(x)).err().unwrap();
                assert_eq!(
                    e.message,
                    serde_json::from_str::<Json>(response(x)).unwrap()["detail"]
                );
            }
            _ => {}
        }
    }
    let hourly_case: Json = serde_json::from_str(HOURLY).unwrap();
    let first = &hourly_case["exchanges"][0];
    let now = date(case["setup"]["now"].as_str().unwrap());
    legacy
        .optimize_hourly(&hourly(request(first)), &now, Some(10))
        .unwrap();
    check(
        legacy.genetic0().unwrap().unwrap(),
        &hourly_case["exchanges"][2],
    );
    check(legacy.genetic().unwrap().unwrap(), &case["exchanges"][1]);
    let report = legacy.hourly_pdf().unwrap().to_vec();
    legacy.before_publish(&o, None).unwrap();
    check(legacy.genetic0().unwrap().unwrap(), &case["exchanges"][6]);
    assert_eq!(legacy.hourly_pdf().unwrap(), report);
    o.plan.battery_discharge_limit.as_mut_slice()[0] = 0.5;
    assert_eq!(
        legacy.before_publish(&o, Some(&c)).unwrap_err().class,
        "LegacyRepresentationError"
    );
    check(legacy.genetic().unwrap().unwrap(), &case["exchanges"][1]);
    legacy.before_publish(&o, None).unwrap();
    assert!(legacy.genetic().is_err());
    assert!(legacy.genetic0().is_err());
    assert!(legacy.configured_pdf().is_some());
}
#[test]
fn validation() {
    let empty = model_validate_json(configured_request(), "{}", None).unwrap();
    assert!(
        Compatibility::from_model(&empty)
            .unwrap()
            .0
            .observations
            .soc
            .is_empty()
    );
    for input in [
        json!({"soc":{"x":101}}),
        json!({"forecasts":{"feed_in_tariff_per_wh":0.1}}),
        json!({"start_solution_datetime":"not-a-time"}),
    ] {
        assert!(model_validate_json(configured_request(), &input.to_string(), None).is_err());
    }
}
impl PredictionSource for Empty {
    fn update_data(&mut self) -> eos_optimization::Result<()> {
        Ok(())
    }
    fn key_to_raw_series(&mut self, _: &str) -> eos_optimization::Result<Option<RawSeries>> {
        Ok(None)
    }
}
