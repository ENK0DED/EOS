//! Offline EMS runs with validated configuration and the recorded Python REST exchanges.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;
use base64::Engine;
use eos_cache::cache::CacheEnergyManagementStore;
use eos_config::config::ConfigEos;
use eos_data::{
    container::DataContainer,
    measurement::{Measurement, measurement_record},
    provider::Provider,
    series::{Column, Series},
};
use eos_ems::{
    CANCELLED_ERROR, EnergyManagement, Error, Event, Mode, PREDICTION_UPDATE_ERROR, Published,
    Result, RunInputs, RunOptions, Schedule, Services, Stage, Stop,
};
use eos_optimization::{
    forecast::{RawSeries, raw_series},
    requestmodel::energy_management_run_request,
    solution::{PlanningOutcome, json_dump},
};
use eos_pydantic::{
    model::model_validate_json,
    value::{Dict, Value as Py},
};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    datetime::DateTime,
    datetimeutil::{Formatted, Input, to_datetime},
    tzdb::TzSource,
};
use serde_json::Value as Json;
use std::sync::{
    Arc,
    atomic::{AtomicIsize, Ordering},
};
use support::World;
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

fn with_clock<T>(now: &DateTime, f: impl FnOnce() -> T) -> T {
    with_context(
        Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen((now.timestamp().unwrap() * 1e6).round_ties_even() as i64),
        ),
        f,
    )
}

fn setup(world: &World, config_text: &str) -> (EnergyManagement, ConfigEos, Measurement) {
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
    let Py::Dict(update) = eos_coremodel::pyjson::loads(config_text).unwrap() else {
        panic!()
    };
    config.merge_settings_from_dict(&update).unwrap();
    let Py::List(keys) = config.get_nested_value("devices/measurement_keys").unwrap() else {
        panic!()
    };
    let measurement = Measurement::new(
        config.section("measurement").unwrap(),
        &keys.iter().map(Py::str).collect::<Vec<_>>(),
    )
    .unwrap();
    let mut ems = EnergyManagement::default();
    ems.package_root = support::package_root().into();
    ems.frozen_search = true;
    (ems, config, measurement)
}

struct Forecasts(DataContainer<()>);
impl Services for Forecasts {
    fn raw_series(&mut self, key: &str) -> Result<Option<RawSeries>> {
        raw_series(&mut self.0, &(), key)
    }
    fn update_prediction(
        &mut self,
        _: &DateTime,
        _: &mut Measurement,
        enable: bool,
        update: bool,
    ) -> Result<()> {
        Ok(self.0.update_data(&mut (), enable, update)?)
    }
}

fn options(text: &str) -> RunOptions {
    let request = RunInputs::from_model(
        &model_validate_json(energy_management_run_request(), text, None).unwrap(),
    )
    .unwrap();
    RunOptions {
        mode: Some(Mode::Optimization),
        request,
        ..Default::default()
    }
}

fn run(trace: &Json) {
    let world = World::new("ems");
    let mut observation = date(trace["setup"]["now"].as_str().unwrap());
    let exchanges = trace["exchanges"].as_array().unwrap();
    let (mut ems, mut config, mut measurement) = with_clock(&observation, || {
        setup(
            &world,
            exchanges[0]["request"]["body"]["text"].as_str().unwrap(),
        )
    });
    let mut forecasts = Forecasts(DataContainer::new(vec![]));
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
                    let name = t.rsplit('/').next().unwrap();
                    let class = measurement_record(vec![key.clone()]);
                    let provider = Provider::new(name, class, |_: &()| true, |_, _, _| Ok(()));
                    forecasts.0.providers.push(Box::new(provider));
                    let values: Vec<f64> = serde_json::from_value(values.clone()).unwrap();
                    let origin = with_clock(&observation, || ems.ensure_start_datetime(&config))
                        .unwrap()
                        .int_timestamp()
                        .unwrap();
                    let index = (0..values.len())
                        .map(|i| (origin + i as i64 * 3600) * 1_000_000)
                        .collect();
                    forecasts
                        .0
                        .provider_by_id(name)
                        .unwrap()
                        .sequence_mut()
                        .key_from_series(key, &Series::new(None, index, Column::Float(values)))
                        .unwrap();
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
                let key = query.next().unwrap();
                measurement
                    .sequence
                    .update_value(
                        &at,
                        vec![(
                            key.into(),
                            Py::Float(query.next().unwrap().parse().unwrap()),
                        )],
                    )
                    .unwrap();
            }
            "/v1/energy-management/run" => {
                let before = ems.last_run_datetime().cloned();
                let result = with_clock(&observation, || {
                    ems.run_mut(
                        &mut config,
                        &mut measurement,
                        &mut forecasts,
                        &options(text),
                    )
                });
                if x["response"]["status"] == 422 {
                    assert_eq!(
                        result.err().unwrap().message,
                        response(x)["detail"],
                        "{label}"
                    );
                    assert_eq!(
                        ems.last_run_datetime().map(|d| d.timestamp().unwrap()),
                        before.as_ref().map(|d| d.timestamp().unwrap())
                    );
                } else {
                    let published = result.unwrap().unwrap();
                    compare(
                        label,
                        &json(&json_dump(&published.energy_management_plan).unwrap()),
                        &response(x),
                    );
                }
                assert_eq!(ems.stage(), Stage::Idle);
            }
            "/v1/energy-management/plan" => compare(
                label,
                &json(&json_dump(ems.plan().unwrap()).unwrap()),
                &response(x),
            ),
            "/v1/energy-management/optimization/solution" => compare(
                label,
                &json(&ems.optimization_solution().unwrap().as_json().unwrap()),
                &response(x),
            ),
            "/v1/energy-management/optimization/solution/OHMRAKEL42" => compare(
                label,
                &json(&json_dump(ems.ohmrakel42_solution().unwrap()).unwrap()),
                &response(x),
            ),
            "/v1/energy-management/thermal-plan" => compare(
                label,
                &Json::Array(
                    ems.thermal_plans()
                        .iter()
                        .map(|plan| json(&json_dump(plan).unwrap()))
                        .collect(),
                ),
                &response(x),
            ),
            t if t.starts_with("/optimize?") => break,
            _ => {}
        }
    }
    assert!(ems.planning_outcome().is_some());
}
fn replay(text: &str) {
    eos_emplan::emplan::ids::with_rest_uuids(|| run(&serde_json::from_str(text).unwrap()));
}
#[test]
fn hourly() {
    replay(include_str!("../../../../parity/rest/golden/e/run.json"));
}
#[test]
fn sequence() {
    replay(include_str!(
        "../../../../parity/rest/golden/e/sequence.json"
    ));
}
#[test]
fn configured() {
    replay(include_str!(
        "../../../../parity/rest/golden/e/configured.json"
    ));
}

#[derive(Default)]
struct Hooks {
    events: Vec<&'static str>,
    reject: bool,
    refuse: bool,
    fail_notify: bool,
    prediction_hours: Option<i64>,
    acquired_interval: Option<i64>,
    /// The server stops this many questions after the event.
    stop: Option<(&'static str, isize)>,
    left: Arc<AtomicIsize>,
}
/// More questions than a run has.
const FAR: isize = isize::MAX / 2;
impl Hooks {
    fn event(&mut self, event: &'static str) {
        self.events.push(event);
        if let Some((_, questions)) = self.stop.filter(|(after, _)| *after == event) {
            self.left.store(questions, Ordering::Relaxed);
        }
    }
}
impl Services for Hooks {
    fn stop(&self) -> Option<Stop> {
        self.stop?;
        let left = self.left.clone();
        Some(Arc::new(move || left.fetch_sub(1, Ordering::Relaxed) <= 0))
    }
    fn adapter_mut(
        &mut self,
        config: &mut ConfigEos,
        stage: Stage,
        start: &DateTime,
        observation: &DateTime,
        _: &mut Measurement,
        force: bool,
        published: Option<&Published>,
    ) -> Result<()> {
        assert!(!force);
        assert!(start.timestamp()? < observation.timestamp()?);
        self.event(stage.as_str());
        if stage == Stage::DataAcquisition {
            if let Some(interval) = self.acquired_interval {
                config
                    .assign("optimization", "interval_sec", Py::from(interval))
                    .unwrap();
            }
            if let Some(hours) = self.prediction_hours {
                config
                    .assign("prediction", "hours", Py::from(hours))
                    .unwrap();
            }
            config
                .assign(
                    "ems",
                    "notify_url",
                    Py::from("https://example.invalid/ready"),
                )
                .unwrap();
        } else {
            assert!(published.is_some())
        }
        Err(Error::value("adapter offline"))
    }
    fn update_prediction(
        &mut self,
        _: &DateTime,
        _: &mut Measurement,
        enable: bool,
        update: bool,
    ) -> Result<()> {
        assert!(enable && update);
        self.event("update");
        Err(Error::value("provider offline"))
    }
    fn before_planning(&mut self, _: &eos_optimization::task::PlanningTask<'_>) -> Result<()> {
        self.event("resolved");
        if self.refuse {
            return Err(Error::value("too many devices"));
        }
        Ok(())
    }
    fn plan_committed(&mut self) {
        self.event("committed");
    }
    fn before_publish(&mut self, _: &PlanningOutcome<'_>) -> Result<()> {
        self.event("prepare");
        if self.reject {
            Err(Error::value("translation failed"))
        } else {
            Ok(())
        }
    }
    fn notify(&mut self, url: &str, event: &Json) -> Result<()> {
        self.event("notify");
        assert_eq!(url, "https://example.invalid/ready");
        assert_eq!(event["algorithm"], "OHMRAKEL42");
        assert_eq!(event["event"], "optimization_completed");
        assert_eq!(event["duration_s"], 0.);
        if self.fail_notify {
            Err(Error::value("no receiver"))
        } else {
            Ok(())
        }
    }
}

#[test]
fn acquisition_realigns_the_start_for_the_updated_grid() {
    let now = date("2026-09-16T08:40:00+02:00");
    with_clock(&now, || {
        let world = World::new("retime");
        let (mut ems, mut config, mut measurement) =
            setup(&world, r#"{"optimization":{"interval_sec":3600}}"#);
        let mut opts = options("{}");
        opts.mode = Some(Mode::Prediction);
        opts.start_datetime = Some(now.clone());
        opts.force_enable = true;
        opts.force_update = true;
        let mut hooks = Hooks {
            acquired_interval: Some(900),
            ..Default::default()
        };
        let e = ems
            .run_mut(&mut config, &mut measurement, &mut hooks, &opts)
            .err()
            .unwrap();
        assert_eq!(e.class, PREDICTION_UPDATE_ERROR);
        assert!(!e.message.contains("offline"), "{e}");
        assert_eq!(
            ems.start_datetime().unwrap().timestamp().unwrap(),
            date("2026-09-16T08:30:00+02:00").timestamp().unwrap()
        );
        assert_eq!(hooks.events, ["DATA_AQUISITION", "update"]);
    });
}

#[test]
fn workload_checks_acquired_settings_before_refresh_and_keeps_the_last_plan() {
    let now = date("2026-09-16T00:12:34+02:00");
    with_clock(&now, || {
        let world = World::new("run-size");
        let (mut ems, mut config, mut measurement) = setup(
            &world,
            r#"{"ems":{"interval":60,"mode":"OPTIMIZATION"},
                "optimization":{"horizon_hours":2,"tail_horizon_hours":0,"interval_sec":3600},
                "devices":{"inverters":{"inv1":{"profile_adjustment":{"nominal_power_w":8000}}}}}"#,
        );
        let mut opts = options(
            r#"{"forecasts":{"pv_forecast_wh":[0,0],"total_load":[500,500],
            "electricity_price_per_wh":[0.0003,0.0003],"feed_in_tariff_per_wh":[0,0]}}"#,
        );
        opts.start_datetime = Some(now.clone());
        opts.force_enable = true;
        opts.force_update = true;
        opts.binary_discharge = true;
        let mut hooks = Hooks::default();
        // All four overrides bypass live arrays, including a short prediction budget.
        for hours in [1, 38400] {
            hooks.prediction_hours = Some(hours);
            assert!(
                ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts)
                    .unwrap()
                    .is_some()
            );
        }
        let old = json(&json_dump(ems.plan().unwrap()).unwrap());
        let completed = ems.last_run_datetime().unwrap().timestamp().unwrap();
        config.assign("prediction", "hours", Py::from(48)).unwrap();
        opts.request.forecasts.total_load = None;
        hooks.events.clear();
        let e = ems
            .run_mut(&mut config, &mut measurement, &mut hooks, &opts)
            .err()
            .unwrap();
        assert!(e.is_value_error() && e.message.contains("38400"), "{e}");
        assert_eq!(hooks.events, ["DATA_AQUISITION"]);
        let mut schedule = Schedule::default();
        let e = schedule
            .tick(|| 60., &mut ems, &config, &mut measurement, &mut hooks)
            .unwrap_err();
        assert!(
            e.is_value_error() && e.message.contains("prediction.hours"),
            "{e}"
        );
        assert_eq!(schedule.run_count, 1);
        assert_eq!(hooks.events, ["DATA_AQUISITION"]);
        assert_eq!(ems.stage(), Stage::Idle);
        assert_eq!(
            ems.last_run_datetime().unwrap().timestamp().unwrap(),
            completed
        );
        assert_eq!(json(&json_dump(ems.plan().unwrap()).unwrap()), old);
        // A configured prediction run logs a failed provider, a requested one fails.
        config
            .assign("ems", "mode", Py::from("PREDICTION"))
            .unwrap();
        for mode in [None, Some(Mode::Prediction)] {
            hooks.events.clear();
            opts.mode = mode;
            let run = ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts);
            assert_eq!(run.is_err(), mode.is_some());
            assert_eq!(hooks.events, ["DATA_AQUISITION", "update"]);
            assert!(ems.log.iter().any(|s| s.contains("provider offline")));
        }
    });
}

#[test]
fn predictions_are_updated_once_per_run_and_a_provider_alone() {
    #[derive(Default)]
    struct Updates {
        origin: i64,
        failures: usize,
        calls: Vec<String>,
        stages: Vec<Stage>,
        times: Option<eos_ems::RunTimes>,
    }
    impl Updates {
        fn update(&mut self, name: &str, start: &DateTime) -> Result<()> {
            assert_eq!(start.int_timestamp()?, self.origin);
            self.calls.push(name.into());
            self.stages.push(self.times.as_ref().unwrap().stage());
            if self.failures > 0 {
                self.failures -= 1;
                return Err(Error::value("token=secret"));
            }
            Ok(())
        }
    }
    impl Services for Updates {
        fn adapter(
            &mut self,
            _: Stage,
            _: &DateTime,
            _: &mut Measurement,
            _: bool,
            _: Option<&Published>,
        ) -> Result<()> {
            self.calls.push("adapter".into());
            Ok(())
        }
        fn update_prediction(
            &mut self,
            start: &DateTime,
            _: &mut Measurement,
            _: bool,
            _: bool,
        ) -> Result<()> {
            self.update("all", start)
        }
        fn update_provider(
            &mut self,
            _: &ConfigEos,
            id: &str,
            start: &DateTime,
            _: &mut Measurement,
            enable: bool,
            update: bool,
        ) -> Result<()> {
            assert!(enable && !update);
            self.update(id, start)
        }
        fn raw_series(&mut self, _: &str) -> Result<Option<RawSeries>> {
            Ok(Some(RawSeries {
                records: (0..4)
                    .map(|i| ((self.origin + i * 3600) * 1_000_000_000, 500.))
                    .collect(),
            }))
        }
    }
    let now = date("2026-09-16T00:12:34+02:00");
    with_clock(&now, || {
        let world = World::new("updates");
        let (mut ems, config, mut measurement) = setup(
            &world,
            r#"{"general":{"latitude":52.52,"longitude":13.405},"prediction":{"hours":4},
                "optimization":{"horizon_hours":2,"tail_horizon_hours":0,"interval_sec":3600},
                "devices":{"inverters":{"inv1":{"profile_adjustment":{"nominal_power_w":8000}}}}}"#,
        );
        let opts = options(
            r#"{"forecasts":{"pv_forecast_wh":[0,0],
            "electricity_price_per_wh":[0.0003,0.0003],"feed_in_tariff_per_wh":[0,0]}}"#,
        );
        for (failures, updates) in [(0, 1), (1, 2)] {
            let mut services = Updates {
                origin: date("2026-09-16T00:00:00+02:00").int_timestamp().unwrap(),
                failures,
                times: Some(ems.run_times()),
                ..Default::default()
            };
            assert!(
                ems.run(&config, &mut measurement, &mut services, &opts)
                    .unwrap()
                    .is_some()
            );
            let all = services.calls.iter().filter(|c| *c == "all").count();
            assert_eq!(all, updates, "a failed update is tried once more");

            services.calls.clear();
            services.stages.clear();
            services.failures = failures;
            CacheEnergyManagementStore::setitem(&ems.cache, Py::from("cached"), Py::from(1))
                .unwrap();
            let result = ems.update_prediction_provider(
                &config,
                &mut measurement,
                &mut services,
                "LoadVrm",
                true,
                false,
            );
            assert_eq!(services.calls, ["LoadVrm"], "no adapter, no other provider");
            assert_eq!(services.stages, [Stage::ForecastRetrieval]);
            assert_eq!(ems.stage(), Stage::Idle);
            assert_eq!(CacheEnergyManagementStore::len(&ems.cache), 0);
            assert_eq!(result.is_err(), failures == 1);
            if let Err(e) = result {
                assert_eq!(e.class, PREDICTION_UPDATE_ERROR);
                assert_eq!(
                    e.message,
                    "Prediction provider 'LoadVrm' failed, see the EOS log."
                );
            }
        }
    });
}

#[test]
fn a_run_ends_at_the_next_step_when_the_server_stops() {
    let trace: Json =
        serde_json::from_str(include_str!("../../../../parity/rest/golden/e/run.json")).unwrap();
    let now = date(trace["setup"]["now"].as_str().unwrap());
    with_clock(&now, || {
        let world = World::new("stopping");
        let body = |i: usize| {
            trace["exchanges"][i]["request"]["body"]["text"]
                .as_str()
                .unwrap()
        };
        let (mut ems, mut config, mut measurement) = setup(&world, body(0));
        // The clock of the server, on which several threads search.
        ems.frozen_search = false;
        let mut opts = options(body(1));
        opts.force_enable = true;
        opts.force_update = true;
        // Returns how often the run asked after the event, and what had happened.
        let mut run = |after: Option<&'static str>, questions: isize| {
            let mut hooks = Hooks {
                stop: Some((after.unwrap_or("start"), questions)),
                ..Default::default()
            };
            let left = hooks.left.clone();
            left.store(if after.is_none() { 0 } else { FAR }, Ordering::Relaxed);
            let result = ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts);
            let class = result.map(drop).err().map(|error| error.class);
            assert_eq!(ems.stage(), Stage::Idle);
            assert!(ems.take_failure().is_none());
            assert!(!ems.log.iter().any(|line| line.contains("run failed")));
            let asked = questions - left.load(Ordering::Relaxed);
            let planned = ems.plan().is_some();
            (
                asked,
                hooks.events,
                class == Some(CANCELLED_ERROR),
                planned,
            )
        };
        let steps = ["DATA_AQUISITION", "update", "resolved"];
        assert_eq!(run(None, 0).1, [""; 0]);
        for (count, step) in steps.iter().enumerate() {
            let (_, events, cancelled, planned) = run(Some(step), 0);
            assert_eq!(events, steps[..=count]);
            assert!(cancelled && !planned);
        }
        // The question before the search, then those of the search and the last one.
        let (stopped, events, cancelled, planned) = run(Some("resolved"), 1);
        assert_eq!(events, steps);
        assert!(cancelled && !planned);
        assert!(stopped > 2, "the search did not ask");
        let (complete, events, cancelled, planned) = run(Some("resolved"), FAR);
        assert_eq!(events.last(), Some(&"CONTROL_DISPATCH"));
        assert!(!cancelled && planned);
        assert!(
            stopped < complete,
            "the search went on: {stopped} of {complete}"
        );
        let (_, events, cancelled, _) = run(Some("committed"), 0);
        assert_eq!(events.last(), Some(&"notify"), "no command after the stop");
        assert!(cancelled);
    });
}

#[test]
fn acquisition_publication_and_dispatch() {
    let trace: Json =
        serde_json::from_str(include_str!("../../../../parity/rest/golden/e/run.json")).unwrap();
    let now = date(trace["setup"]["now"].as_str().unwrap());
    with_clock(&now, || {
        let world = World::new("hooks");
        let exchanges = &trace["exchanges"];
        let (mut ems, mut config, mut measurement) = setup(
            &world,
            exchanges[0]["request"]["body"]["text"].as_str().unwrap(),
        );
        let mut opts = options(exchanges[1]["request"]["body"]["text"].as_str().unwrap());
        opts.force_enable = true;
        opts.force_update = true;
        let mut hooks = Hooks {
            fail_notify: true,
            ..Default::default()
        };
        CacheEnergyManagementStore::setitem(&ems.cache, Py::from("cached"), Py::from(1)).unwrap();
        for first in [true, false] {
            hooks.events.clear();
            ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts)
                .unwrap();
            assert_eq!(
                hooks.events,
                [
                    "DATA_AQUISITION",
                    "update",
                    "resolved",
                    "prepare",
                    "committed",
                    "notify",
                    "CONTROL_DISPATCH"
                ]
            );
            assert_eq!(CacheEnergyManagementStore::len(&ems.cache), 0);
            assert_eq!(ems.log.iter().any(|s| s.contains("no receiver")), first);
            assert!(ems.take_failure().is_none());
        }
        let old = json(&json_dump(ems.plan().unwrap()).unwrap());
        hooks.events.clear();
        hooks.reject = true;
        assert_eq!(
            ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts)
                .err()
                .unwrap()
                .message,
            "translation failed"
        );
        assert_eq!(
            hooks.events,
            ["DATA_AQUISITION", "update", "resolved", "prepare"]
        );
        assert_eq!(ems.stage(), Stage::Idle);
        let failure = ems.take_failure().unwrap();
        assert!(ems.failure().is_none());
        assert_eq!(failure.stage, Stage::Optimization);
        assert_eq!(failure.error.message, "translation failed");
        let events = [
            Event::RunStarted,
            Event::AcquisitionFailed,
            Event::PredictionStarted,
            Event::PredictionFailed,
            Event::OptimizationStarted,
            Event::TaskResolved,
            Event::OptimizationFailed,
        ];
        assert_eq!(failure.events, events);
        // An input the services refuse is no failure of the planning.
        hooks.refuse = true;
        let refused = ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts);
        assert!(refused.is_err());
        let failure = ems.take_failure().unwrap();
        assert_eq!(failure.events, [&events[..5], &events[6..]].concat());
        hooks.refuse = false;
        assert_eq!(old, json(&json_dump(ems.plan().unwrap()).unwrap()));
        hooks.reject = false;
        hooks.fail_notify = false;
        ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts)
            .unwrap();
        assert!(ems.log.iter().any(|s| s.contains("works again")));
        for mode in [Mode::Disabled, Mode::Prediction] {
            hooks.events.clear();
            opts.mode = Some(mode);
            let run = ems.run_mut(&mut config, &mut measurement, &mut hooks, &opts);
            assert!(matches!(run, Ok(None)) == (mode == Mode::Disabled));
            assert_eq!(
                hooks.events.len(),
                if mode == Mode::Disabled { 0 } else { 2 }
            );
        }
    });
}

#[test]
fn scheduled_attempts_and_repeated_hour() {
    let world = World::new("scheduler");
    let (mut ems, mut config, mut measurement) =
        setup(&world, r#"{"ems":{"interval":60,"mode":"OPTIMIZATION"}}"#);
    let mut schedule = Schedule::default();
    config.assign("prediction", "hours", Py::from(6)).unwrap();
    // The first run is due at once, whatever the uptime of the host.
    assert!(
        schedule
            .tick(|| 0.5, &mut ems, &config, &mut measurement, &mut ())
            .is_err()
    );
    assert!(
        !schedule
            .tick(|| 59., &mut ems, &config, &mut measurement, &mut ())
            .unwrap()
    );
    assert!(
        ems.log
            .iter()
            .any(|message| message.starts_with("Prediction horizon 6 h is shorter"))
    );
    assert!(ems.log.iter().any(|message| message.contains("run failed")));
    config.assign("ems", "interval", Py::Float(90.)).unwrap();
    config
        .assign("ems", "mode", Py::from("PREDICTION"))
        .unwrap();
    assert!(
        !schedule
            .tick(|| 90., &mut ems, &config, &mut measurement, &mut ())
            .unwrap()
    );
    assert!(
        schedule
            .tick_mut(|| 90.5, &mut ems, &mut config, &mut measurement, &mut ())
            .unwrap()
    );
    assert_eq!(schedule.run_count, 2);
    assert!(ems.last_run_datetime().is_none());
    for offset in ["+01:00", "+02:00"] {
        let at = date(&format!("2026-10-25T02:36:47{offset}"));
        let start = ems.set_start_datetime(at.clone(), 900).unwrap();
        assert_eq!(
            start.to_iso8601_string().unwrap(),
            format!("2026-10-25T02:30:00{offset}")
        );
        assert!(ems.set_start_datetime(at, 30).is_err());
    }
}

#[test]
fn presence_observations_and_run_absences() {
    use eos_optimization::{
        grid::add_seconds, live::LiveMeasurements, live_thermal::LiveThermal, thermal::ThermalData,
    };
    use eos_thermal::quality::MeasurementSample;
    let world = World::new("presence");
    let (ems, config, mut measurement) = setup(
        &world,
        r#"{
            "presence":{"provider":"PresenceHistory","zones":{"living":{"measurement_key":"away"}}},
            "measurement":{"channels":{"away":{"quantity":"presence","unit":"1"}}}
        }"#,
    );
    let now = date("2026-09-16T10:15:00+02:00");
    measurement
        .import_samples(&[MeasurementSample {
            date_time: now.clone(),
            key: "away".into(),
            value: Some(1.0),
            quality: Default::default(),
        }])
        .unwrap();
    let readings = LiveMeasurements {
        store: std::cell::RefCell::new(&mut measurement),
        observation: &now,
    };
    let opts =
        options(r#"{"absences":[{"zone_ids":["living"],"start":"2026-09-16T10:30:00+02:00"}]}"#);
    let next = add_seconds(&now, 900).unwrap();
    let starts = [now.clone(), next.clone(), add_seconds(&now, 3600).unwrap()];
    let mut history = LiveThermal {
        config: &config,
        measurements: &readings,
        history: &ems.presence,
        cache: &ems.cache,
        start: &now,
        absences: &opts.request.absences,
    };
    let result = history.presence("living", &starts, &next).unwrap();
    assert_eq!(result[0].source, "sensor_present");
    assert_eq!(result[0].probability, Some(1.0));
    assert_eq!(result[1].source, "sensor_present");
    assert_eq!(result[2].source, "reported_absence");
    history.absences = &[];
    let result = history.presence("living", &starts, &next).unwrap();
    assert_ne!(result[2].source, "reported_absence");
}

#[test]
fn resource_registry_uses_shared_files() {
    use eos_optimization::devices::{RegistryCache, ResourceRegistry};
    let world = World::new("registry");
    let ems = EnergyManagement::default();
    let mut cache = ems.cache.as_ref();
    eos_cache::filestore::set_tempdir(cache, Some(world.root.clone()));
    let mut restored = ResourceRegistry::default();
    ResourceRegistry::new(true, 8192).save(&mut cache).unwrap();
    assert_eq!(restored.load(&cache).unwrap(), None);
    assert!(restored.keep_history);
    assert_eq!(restored.history_size, 8192);
    ResourceRegistry::new(true, 3).save(&mut cache).unwrap();
    assert_eq!(restored.load(&cache).unwrap(), None);
    assert_eq!(restored.history_size, 3);
    cache.replace("resource_registry", "{").unwrap();
    assert!(restored.load(&cache).unwrap().is_some());
    assert_eq!(restored.history_size, 3);
}

#[test]
fn operating_point_and_planning_soc_use_distinct_freshness_limits() {
    use eos_devsettings::batterymeasurement::{BatteryMeasurementKeys, measure_operating_point};
    use eos_optimization::{grid::add_seconds, live::LiveMeasurements};
    let trace: Json =
        serde_json::from_str(include_str!("../../../../parity/rest/golden/e/run.json")).unwrap();
    let now = date(trace["setup"]["now"].as_str().unwrap());
    with_clock(&now, || {
        let world = World::new("operating-point");
        let exchanges = &trace["exchanges"];
        let (mut ems, mut config, mut measurement) = setup(
            &world,
            exchanges[0]["request"]["body"]["text"].as_str().unwrap(),
        );
        config
            .assign("optimization", "measurement_max_age_seconds", Py::from(300))
            .unwrap();
        let mut opts = options(exchanges[1]["request"]["body"]["text"].as_str().unwrap());
        opts.binary_discharge = true;
        let keys = BatteryMeasurementKeys::of_device("bat1");
        measurement
            .sequence
            .update_value(
                &add_seconds(&now, -301).unwrap(),
                vec![
                    (keys.soc_factor.clone(), Py::Float(0.61)),
                    (keys.temperature_degc.clone(), Py::Float(8.5)),
                    (keys.discharge_power_w.clone(), Py::Float(-910.0)),
                ],
            )
            .unwrap();
        let op = measure_operating_point(
            &keys,
            &LiveMeasurements {
                store: std::cell::RefCell::new(&mut measurement),
                observation: &now,
            },
            &mut vec![],
        );
        assert_eq!(op.temperature_degc, 8.5);
        assert_eq!(op.soc_factor, 0.61);
        assert_eq!(op.discharge_power_w, Some(910.0));
        opts.request.observations.soc.clear();
        let run = ems
            .run(&config, &mut measurement, &mut (), &opts)
            .unwrap()
            .unwrap();
        assert_eq!(run.task.problem.batteries[0].initial_soc_pct, 0.0);
        assert_eq!(run.task.search.battery_discharge_levels, [vec![1.0]]);
        assert!(
            run.task
                .warnings
                .iter()
                .any(|w| w.code == "battery_soc_missing")
        );
        assert!(
            ems.log
                .iter()
                .any(|message| message.contains("planned as 0 %"))
        );
        measurement
            .sequence
            .update_value(&now, vec![(keys.soc_factor, Py::Float(0.625))])
            .unwrap();
        for expected in [62.5, 37.5] {
            let run = ems
                .run(&config, &mut measurement, &mut (), &opts)
                .unwrap()
                .unwrap();
            assert_eq!(run.task.problem.batteries[0].initial_soc_pct, expected);
            assert!(
                !run.task
                    .warnings
                    .iter()
                    .any(|w| w.code == "battery_soc_missing")
            );
            opts.request.observations.soc.insert("bat1".into(), 37.5);
        }
    });
}

#[test]
fn heating_warnings_distinguish_omission_from_unknown_presence() {
    use eos_optimization::grid::add_seconds;

    struct Weather(i64);
    impl Services for Weather {
        fn raw_series(&mut self, key: &str) -> Result<Option<RawSeries>> {
            Ok((key == "weather_temp_air").then(|| RawSeries {
                records: (0..48)
                    .map(|i| ((self.0 + i * 3600) * 1_000_000_000, 4.))
                    .collect(),
            }))
        }
    }

    let trace: Json =
        serde_json::from_str(include_str!("../../../../parity/rest/golden/e/run.json")).unwrap();
    let now = date("2026-09-16T00:00:00+02:00");
    with_clock(&now, || {
        let world = World::new("heating");
        let (mut ems, mut config, mut measurement) = setup(
            &world,
            r#"{
            "prediction":{"hours":48},
            "optimization":{"horizon_hours":1,"tail_horizon_hours":0,"terminal_value_mode":"FIXED","interval_sec":3600},
            "devices":{"inverters":{"inv1":{"profile_adjustment":{"nominal_power_w":8000}}},"heat_sources":{"hp":{
                "device_id":"hp","enabled":true,"kind":"heat_pump","zone_ids":["living"],
                "heat_pump":{"preset":"aira_6","delivery_temperature_c":35},
                "max_electric_power_w":3000,"electric_power_measurement_key":"power",
                "thermal_power_measurement_key":"heat"
            }}},
            "thermal":{"zones":{"living":{
                "zone_id":"living","enabled":true,"model_reference":"calibrated",
                "model_parameters":{"room_loss_per_hour":0.12,"room_mass_exchange_per_hour":0.6,
                    "mass_capacity_ratio":4,"heat_gain_kelvin_per_kwh":1.8},
                "comfort":{"min_temperature_c":20,"target_temperature_c":21,"max_temperature_c":23},
                "room_temperature_measurement_key":"room","outdoor_temperature_measurement_key":"outside",
                "presence_area_id":"home","minimum_state_history_hours":1
            }}},
            "measurement":{"channels":{
                "motion":{"quantity":"presence","unit":"1"},
                "room":{"quantity":"temperature","unit":"degC"},
                "outside":{"quantity":"temperature","unit":"degC"},
                "power":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":180},
                "heat":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":180}
            }},
            "presence":{"provider":"PresenceHistory","zones":{"home":{"measurement_key":"motion"}}}
        }"#,
        );
        let mut weather = Weather(now.int_timestamp().unwrap());
        let mut opts = options(
            trace["exchanges"][1]["request"]["body"]["text"]
                .as_str()
                .unwrap(),
        );
        opts.request.observations.soc.clear();
        let reading = |minutes: i64, measurement: &mut Measurement| {
            measurement
                .sequence
                .update_value(
                    &add_seconds(&now, -60 * minutes).unwrap(),
                    vec![
                        ("room".into(), Py::Float(20.8)),
                        ("outside".into(), Py::Float(4.0)),
                        ("power".into(), Py::Float(1200.)),
                        ("heat".into(), Py::Float(3200.)),
                    ],
                )
                .unwrap();
        };
        for reason in ["electric power", "Insufficient contiguous room history"] {
            let run = ems
                .run(&config, &mut measurement, &mut weather, &opts)
                .unwrap()
                .unwrap();
            let solution = json(&json_dump(&run.solution).unwrap());
            let warning = &solution["warnings"][0];
            assert_eq!(warning["code"], "thermal_not_planned", "{warning}");
            assert_eq!(warning["devices"], serde_json::json!(["hp"]));
            assert!(
                warning["message"].as_str().unwrap().contains(reason),
                "{warning}"
            );
            assert!(run.thermal_plans.is_empty());
            assert!(
                ems.log
                    .iter()
                    .any(|line| line.contains("hp was omitted") && line.contains(reason))
            );
            reading(0, &mut measurement);
        }
        for minute in 1..=60 {
            reading(minute, &mut measurement);
        }
        for expected in [
            vec!["presence_missing"],
            vec!["presence_stale", "presence_insufficient_history"],
        ] {
            // The plan has to outlast the pause until the next run.
            let short = expected.len() > 1;
            let interval = if short { 1800. } else { 1799. };
            config
                .assign("ems", "interval", Py::Float(interval))
                .unwrap();
            config
                .assign("thermal", "plan_ttl_seconds", Py::from(1800))
                .unwrap();
            let run = ems
                .run(&config, &mut measurement, &mut weather, &opts)
                .unwrap()
                .unwrap();
            assert_eq!(
                run.task
                    .warnings
                    .iter()
                    .map(|w| w.code.as_str())
                    .collect::<Vec<_>>(),
                expected,
                "{:?}",
                run.task.warnings
            );
            assert!(run.task.warnings.iter().all(|w| w.devices == ["hp"]));
            assert_eq!(run.thermal_plans.len(), 1);
            assert_eq!(
                run.task.thermal[0].presence_comfort_weight.as_deref(),
                Some([1.0].as_slice())
            );
            let warning = "The thermal plan is valid for 1800 s, but the next run starts after \
                           1800 s at the earliest.";
            assert_eq!(ems.log.iter().any(|line| line.starts_with(warning)), short);
            measurement
                .sequence
                .update_value(
                    &add_seconds(&now, -3600).unwrap(),
                    vec![("motion".into(), Py::Float(0.))],
                )
                .unwrap();
        }
        // Complete electrical overrides leave weather optional. A live array
        // failure must omit the heat pump without blocking the electrical plan.
        config
            .assign("prediction", "hours", Py::from(38400))
            .unwrap();
        let published = ems
            .run(&config, &mut measurement, &mut (), &opts)
            .unwrap()
            .unwrap();
        assert!(published.thermal_plans.is_empty());
        let warning = &published.task.warnings[0];
        assert_eq!(warning.code, "thermal_not_planned");
        assert!(warning.message.contains("38400"), "{warning:?}");

        config
            .assign("prediction", "hours", Py::from(5000))
            .unwrap();
        config
            .assign("optimization", "horizon_hours", Py::from(72))
            .unwrap();
        let limit = eos_ems::workload(&config, &now);
        assert!(
            limit
                .warnings
                .iter()
                .all(|w| !w.contains("hp will be omitted")),
            "{limit:?}"
        );
        for (hours, bound) in [
            (
                73,
                "The presence forecast covers at most 288 quarter hours (72 h); shorten the control horizon.",
            ),
            (4097, "4096"),
        ] {
            config
                .assign("optimization", "horizon_hours", Py::from(hours))
                .unwrap();
            let work = eos_ems::workload(&config, &now);
            assert!(work.errors.is_empty(), "{work:?}");
            assert!(
                work.warnings
                    .iter()
                    .any(|w| w.contains("hp") && w.contains(bound)),
                "{work:?}"
            );
        }
    });
}

#[test]
fn workload_uses_elapsed_local_slots_and_the_forecast_budget() {
    let world = World::new("workload");
    let (_, mut config, _) = setup(
        &world,
        r#"{"prediction":{"hours":48},
            "optimization":{"horizon_hours":24,"tail_horizon_hours":50000,"interval_sec":900}}"#,
    );
    for (timestamp, expected) in [
        ("2026-03-29T03:44:59+02:00", 202),
        ("2026-10-25T02:44:59+02:00", 202),
        ("2026-10-25T02:44:59+01:00", 206),
    ] {
        let w = eos_ems::workload(&config, &date(timestamp));
        assert_eq!(w.control_slots, Some(96));
        assert_eq!(w.tail_slots, Some(96));
        assert_eq!(w.forecast_slots, Some(expected));
        assert_eq!(w.cycle_slots, Some(0));
        assert!(w.errors.is_empty() && w.warnings.is_empty(), "{w:?}");
    }
    config
        .assign("prediction", "hours", Py::from(9597))
        .unwrap();
    let w = eos_ems::workload(&config, &date("2026-10-25T02:59:59+02:00"));
    assert_eq!(w.forecast_slots, Some(38399));
    assert!(w.errors.is_empty() && !w.warnings.is_empty(), "{w:?}");
    let w = eos_ems::workload(&config, &date("2026-10-25T02:00:00+01:00"));
    assert_eq!(w.forecast_slots, Some(38400));
    for detail in ["prediction.hours", "9597", "38400", "midnight"] {
        assert!(w.errors[0].contains(detail), "{w:?}");
    }
}

#[test]
fn workload_counts_effective_cycles_and_limits_each_appliance_separately() {
    let world = World::new("cycles");
    let now = date("2026-09-16T00:00:00+02:00");
    let (_, mut config, _) = setup(
        &world,
        r#"{"prediction":{"hours":251},
            "optimization":{"horizon_hours":250,"interval_sec":3600},
            "devices":{"home_appliances":{
                "dryer":{"num_cycles":4000},
                "washer":{"num_cycles":9999,"cycle_time_windows":{"windows":[
                    {"start_time":"07:00","duration":"2 hours","value":0},
                    {"start_time":"12:00","duration":"2 hours","value":0},
                    {"start_time":"17:00","duration":"2 hours","value":1}]}}
            }}}"#,
    );
    let w = eos_ems::workload(&config, &now);
    assert_eq!(w.cycle_slots, Some(1_000_500));
    assert!(w.errors.is_empty(), "{w:?}");
    assert!(w.warnings.iter().any(|s| s.contains("1000500")), "{w:?}");

    config
        .assign("optimization", "horizon_hours", Py::from(251))
        .unwrap();
    let w = eos_ems::workload(&config, &now);
    for detail in ["dryer", "4000", "251", "1004000", "1000000"] {
        assert!(w.errors[0].contains(detail), "{w:?}");
    }
    let (mut ems, config, mut measurement) = setup(
        &world,
        r#"{"devices":{"home_appliances":{"washer":{"num_cycles":4097}}}}"#,
    );
    let w = eos_ems::workload(&config, &now);
    for detail in ["washer", "num_cycles", "4097", "4096"] {
        assert!(w.errors[0].contains(detail), "{w:?}");
    }
    let mut hooks = Hooks::default();
    let e = ems
        .run(&config, &mut measurement, &mut hooks, &options("{}"))
        .err()
        .unwrap();
    assert!(e.is_value_error());
    assert_eq!(e.message, w.errors[0]);
    assert!(hooks.events.is_empty());
}

#[test]
fn workload_rejects_unrepresentable_dimensions_and_oversized_profiles() {
    let world = World::new("bounds");
    let now = date("2026-09-16T00:00:00+02:00");
    for (settings, field, actual, bound) in [
        (
            r#"{"optimization":{"interval_sec":900,"horizon_hours":9601}}"#,
            "optimization.horizon_hours",
            "38404",
            "38400",
        ),
        (
            r#"{"prediction":{"hours":38401}}"#,
            "prediction.hours",
            "38401",
            "38400",
        ),
        (
            r#"{"prediction":{"hours":0}}"#,
            "prediction.hours",
            "0",
            "1",
        ),
        (
            r#"{"optimization":{"horizon_hours":0}}"#,
            "optimization.horizon_hours",
            "0",
            "1",
        ),
        (
            r#"{"optimization":{"interval_sec":900,"tail_horizon_hours":9223372036854775807}}"#,
            "optimization.tail_horizon_hours",
            "9223372036854775807",
            "2305843009213693951",
        ),
        (
            r#"{"devices":{"home_appliances":{"washer":{"load_profile_power_w":[1],"load_profile_interval_seconds":900000001}}}}"#,
            "load_profile_interval_seconds",
            "900000001",
            "900000000",
        ),
    ] {
        let (_, config, _) = setup(&world, settings);
        let work = eos_ems::workload(&config, &now);
        assert!(
            work.errors
                .iter()
                .any(|e| [field, actual, bound].iter().all(|v| e.contains(v))),
            "{settings}: {work:?}"
        );
    }
}
