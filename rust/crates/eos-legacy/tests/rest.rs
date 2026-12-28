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
fn request(x: &Json) -> &str {
    x["request"]["body"]["text"].as_str().unwrap()
}
fn response(x: &Json) -> &str {
    x["response"]["body"]["text"].as_str().unwrap()
}
fn check(actual: &Value, x: &Json) {
    let encoded =
        eos_pydantic::serialize::model_dump_json(actual, &Default::default(), None).unwrap();
    assert_eq!(encoded, response(x), "{}", x["label"]);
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
    assert!(legacy.hourly_pdf().unwrap().is_none());
    for x in case["exchanges"].as_array().unwrap() {
        let path = x["request"]["target"].as_str().unwrap();
        match path {
            "/visualization_results.pdf" => {
                assert_eq!(
                    legacy.hourly_pdf().unwrap().unwrap(),
                    response(x).as_bytes()
                )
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
    assert!(legacy.configured_pdf().unwrap().is_none());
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
                let before = legacy.hourly_pdf().unwrap().unwrap().to_vec();
                let last = wire(legacy.genetic0().unwrap().unwrap());
                let e = legacy
                    .optimize_hourly(&hourly(request(x)), &now, None)
                    .unwrap_err();
                assert_eq!(
                    serde_json::from_str::<Json>(response(x)).unwrap()["detail"],
                    e.message
                );
                assert_eq!(legacy.hourly_pdf().unwrap().unwrap(), before);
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
    fn latest_reading(&self, _: &str) -> Result<Option<f64>, String> {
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
    let (forecasts, _) = forecasts(
        &grid,
        &mut Empty,
        &inputs.forecasts,
        false,
        true,
        &mut vec![],
    )?;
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
    let task = planning_task(grid, forecasts, resolved, vec![], vec![], vec![], &settings)?;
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
                assert_eq!(
                    legacy.configured_pdf().unwrap().unwrap(),
                    response(x).as_bytes()
                )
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
    let report = legacy.hourly_pdf().unwrap().unwrap().to_vec();
    legacy.before_publish(&o, None).unwrap();
    check(legacy.genetic0().unwrap().unwrap(), &case["exchanges"][6]);
    assert_eq!(legacy.hourly_pdf().unwrap().unwrap(), report);
    let configured = legacy.configured_pdf().unwrap().unwrap().to_vec();
    o.plan.battery_discharge_limit.as_mut_slice()[0] = 0.5;
    o.breakdown.total_eur += 1.0;
    assert_eq!(
        legacy.before_publish(&o, Some(&c)).unwrap_err().class,
        "LegacyRepresentationError"
    );
    check(legacy.genetic().unwrap().unwrap(), &case["exchanges"][1]);
    assert_eq!(legacy.configured_pdf().unwrap().unwrap(), configured);
    legacy.before_publish(&o, None).unwrap();
    assert!(legacy.genetic().is_err());
    assert!(legacy.genetic0().is_err());
    assert_ne!(legacy.configured_pdf().unwrap().unwrap(), configured);
    assert_eq!(legacy.hourly_pdf().unwrap().unwrap(), report);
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

fn local_body(hours: usize) -> Json {
    json!({"ems":{"preis_euro_pro_wh_akku":0.0001,"einspeiseverguetung_euro_pro_wh":0.00007,
 "gesamtlast":(0..hours).map(|i|1000+i).collect::<Vec<_>>(),
 "pv_prognose_wh":vec![3000;hours],
 "strompreis_euro_pro_wh":vec![0.0002;hours]},"pv_akku":null,"inverter":null,"eauto":null})
}
#[test]
fn no_inverter_dst_gap_and_display_inputs() {
    let mut input = local_body(6);
    input["pv_akku"] = json!({"device_id":"bat","capacity_wh":4000,"max_discharge_power_w":0});
    input["ems"]["gesamtlast"][1] = json!("NaN");
    input["temperature_forecast"] = json!([22.0]);
    input["start_solution"] = json!([1]);
    let mut state = Legacy::default();
    let body = hourly(&input.to_string());
    for (now, first) in [
        ("2027-03-28T01:00:00+01:00", 3),
        ("2027-03-28T09:00:00+02:00", 3),
        ("2026-10-25T09:00:00+01:00", 2),
    ] {
        let reply = wire(&state.optimize_hourly(&body, &date(now), Some(2)).unwrap());
        let old = wire(state.genetic0().unwrap().unwrap());
        assert_eq!(
            reply["result"]["Netzbezug_Wh_pro_Stunde"][0],
            1000.0 + f64::from(first)
        );
        assert_eq!(old["missing_forecast_slots"], json!({"total_load":[1]}));
        assert_eq!(old["start_hour"], first);
        let p = &old["parameters"];
        assert_eq!(p["ems"]["gesamtlast"][1], 0.0);
        assert_eq!(p["ems"]["pv_forecast_wh"][1], 3000.0);
        assert!(p["temperature_forecast"].is_null() && p["start_solution"].is_null());
        assert!(p["pv_akku"].get("max_discharge_power_w").is_none());
    }
}
#[test]
fn appliance_windows_and_truncation() {
    let mut state = Legacy::default();
    let now = date("2026-07-01T09:00:00+02:00");
    for (window, hours, expected, energy) in [
        ("10:00", 4, 34, vec![0.0, 0.0]),
        ("22:00", 4, 22, vec![500.0, 500.0]),
        ("10:00", 2, 0, vec![]),
    ] {
        let mut input = local_body(24);
        input["dishwasher"] = json!({"device_id":"washer","duration_h":3,"consumption_wh":1500,
        "time_windows":{"windows":[{"start_time":window,"duration":format!("{hours} hours")}]}
        });
        let reply = state.optimize_hourly(&hourly(&input.to_string()), &now, Some(22));
        if hours == 2 {
            assert_eq!(
                reply.unwrap_err().message,
                "washer: no hourly start fits its time windows."
            );
            continue;
        }
        let reply = wire(&reply.unwrap());
        assert_eq!(reply["washingstart"], expected);
        assert_eq!(reply["result"]["Home_appliance_wh_per_hour"], json!(energy));
        let p = &wire(state.genetic0().unwrap().unwrap())["parameters"]["dishwasher"];
        assert_eq!(
            p["time_windows"]["windows"][0]["start_time"],
            format!("{window}:00.000000")
        );
    }
}

#[test]
fn invalid_inputs_and_zero_power_readback() {
    let now = date("2026-07-01T09:00:00+02:00");
    let mut state = Legacy::default();
    let mut input = local_body(4);
    input["ems"]["gesamtlast"] = json!([1]);
    let error = model_validate_json(hourly_request(), &input.to_string(), None).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Input lists have different lengths")
    );
    assert!(
        state
            .optimize_hourly(&hourly(&local_body(4).to_string()), &now, Some(4))
            .unwrap_err()
            .message
            .contains("start_hour 4")
    );
    for (overrides, expected) in [
        (
            json!({"charge_rates":[0,1.1]}),
            "car: charge rates must be finite factors in [0, 1].",
        ),
        (
            json!({"min_soc_percentage":60,"max_soc_percentage":50}),
            "car: minimum SoC exceeds maximum SoC.",
        ),
    ] {
        let mut input = local_body(4);
        input["eauto"] = json!({"device_id":"car","capacity_wh":4000});
        input["eauto"]
            .as_object_mut()
            .unwrap()
            .extend(overrides.as_object().unwrap().clone());
        assert_eq!(
            state
                .optimize_hourly(&hourly(&input.to_string()), &now, Some(1))
                .unwrap_err()
                .message,
            expected
        );
    }
    let mut input = local_body(4);
    input["pv_akku"] = json!({"device_id":"bat","capacity_wh":4000,"max_charge_power_w":0});
    state
        .optimize_hourly(&hourly(&input.to_string()), &now, Some(1))
        .unwrap();
    assert_eq!(
        state.genetic0().unwrap_err().message,
        "parameters.pv_battery.max_charge_power_w: Input should be greater than 0."
    );
    assert!(state.hourly_pdf().unwrap().is_some());
    input["inverter"] = json!({"device_id":"inv","max_power_wh":1000,"battery_id":"unknown"});
    assert!(
        state
            .optimize_hourly(&hourly(&input.to_string()), &now, Some(1))
            .unwrap_err()
            .message
            .contains("battery_id must match")
    );
}

fn simulated(
    start: &DateTime,
    now: &DateTime,
    interval: i64,
    load: &[f64],
    prices: &[f64],
) -> PlanningOutcome<'static> {
    let grid = build_time_grid(
        &GridSizes {
            interval_seconds: interval,
            horizon_hours: 1,
            tail_horizon_hours: 0,
            prediction_hours: Some(24),
        },
        start,
        now,
    )
    .unwrap();
    let zeros = vec![0.0; load.len()];
    let forecasts =
        eos_optimization::grid::slice_forecasts(&grid, &zeros, load, prices, &zeros).unwrap();
    let mut inverter = eos_models::inverter::InverterParams::new(5000.0);
    inverter.battery_index = None;
    let devices = eos_optimization::requestdevices::ElectricDevices {
        inverters: vec![inverter],
        inverter_ids: vec!["solar".into()],
        ..Default::default()
    };
    let task = planning_task(
        grid,
        forecasts,
        devices,
        vec![],
        vec![],
        vec![],
        &Default::default(),
    )
    .unwrap();
    run_planning(
        task,
        PlanningRun {
            previous: None,
            changed_devices: &[],
            plan_ttl_seconds: 1800,
            clock: None,
        },
    )
    .unwrap()
}

#[test]
fn civil_prefix_preserves_elapsed_energy() {
    for (when, load, price) in [
        (
            "2026-03-29T04:00:00+02:00",
            vec![1., 2., 0., 3., 4.],
            vec![1., 2., 0., 3., 4.],
        ),
        (
            "2026-10-25T04:00:00+01:00",
            vec![1., 2., 7., 5., 6.],
            vec![1., 2., 3.5, 5., 6.],
        ),
    ] {
        let start = date(when);
        let mut state = Legacy::default();
        let series = if when.starts_with("2026-03") {
            vec![1., 2., 3., 4.]
        } else {
            vec![1., 2., 3., 4., 5., 6.]
        };
        let outcome = simulated(&start, &start, 3600, &series, &series);
        state.before_publish(&outcome, None).unwrap();
        let old = wire(state.genetic0().unwrap().unwrap());
        assert_eq!(old["parameters"]["ems"]["total_load"], json!(load));
        assert_eq!(
            old["parameters"]["ems"]["electricity_price_per_wh"],
            json!(price)
        );
    }
}
#[test]
fn partial_quarter_hours_and_forecast_gaps() {
    let start = date("2026-07-01T00:15:00+02:00");
    let now = date("2026-07-01T00:22:30+02:00");
    let prices = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, f64::NAN];
    let mut state = Legacy::default();
    let request = json!({
        "forecasts": {"temperature_forecast": [null, 10, 20, 30, 40, null, 60]},
        "start_solution_datetime": "2026-06-30T22:15:00+02:00",
    });
    let body = model_validate_json(configured_request(), &request.to_string(), None).unwrap();
    let (_, compat) = Compatibility::from_model(&body).unwrap();
    let mut outcome = simulated(
        &start,
        &now,
        900,
        &[f64::NAN, 200., 200., 300., 400., 500., 600.],
        &prices,
    );
    state.before_publish(&outcome, Some(&compat)).unwrap();
    let quarters = wire(state.genetic().unwrap().unwrap());
    assert_eq!(quarters["first_slot_fraction"], 0.5);
    assert_eq!(
        quarters["parameters"]["temperature_forecast"],
        json!([null, 10., 20., 30., 40., null])
    );
    assert_eq!(
        quarters["missing_forecast_slots"],
        json!({"total_load":[0]})
    );
    let hours = wire(state.genetic0().unwrap().unwrap());
    assert_eq!(hours["result"]["load_wh_per_hour"], json!([600., 400.]));
    assert_eq!(hours["result"]["costs_per_hour"], json!([1400., 1600.]));
    assert_eq!(
        hours["result"]["electricity_price"],
        json!([1400.0 / 600.0, 4.0])
    );
    assert_eq!(
        hours["parameters"]["temperature_forecast"],
        json!([20., 40.])
    );
    assert_eq!(
        hours["parameters"]["ems"]["total_load"],
        json!([700., 900.])
    );
    assert_eq!(hours["missing_forecast_slots"], json!({"total_load":[0]}));
    let idle = simulated(&start, &now, 900, &[0.; 7], &prices);
    state.before_publish(&idle, None).unwrap();
    assert_eq!(
        wire(state.genetic0().unwrap().unwrap())["result"]["electricity_price"],
        json!([2.2, 4.0])
    );
    outcome.plan.vehicle_charge =
        eos_numeric::NdArray::from_vec(&[1, 4], vec![0., 1., 1., 1.]).unwrap();
    outcome.task.vehicle_ids.push("ev".into());
    // Model a quarter-hour change with the same inverter and a flexible EV.
    let mut vehicle = eos_models::storage::StorageParams::new(5000.0);
    vehicle.is_vehicle = true;
    let mut args = (*outcome.task.problem).clone();
    args.vehicles.push(vehicle);
    outcome.task.problem = eos_kernel::PlanningProblem::new(args).unwrap();
    outcome.result.final_soc_wh.push(1000.);
    state.before_publish(&outcome, None).unwrap();
    assert!(state.genetic().unwrap().is_some());
    assert_eq!(
        state.genetic0().unwrap_err().message,
        "GENETIC0 cannot express a control change within an hour."
    );
}
