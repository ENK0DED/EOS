//! Replay the cache and database requests and the time fields of the health probe.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::{measurement::Measurement, timestamp::parse_datetime};
use eos_http::{
    app::ResponseModel,
    encode::render_reply,
    eosroutes::ROUTES,
    parity::{Pins, instant_us},
    problem::Raised,
};
use eos_prediction::Prediction;
use eos_pydantic::value::Dict;
use eos_server::admin::{Stores, health, timestamp};
use eos_time::context::with_context;
use serde_json::Value;
use std::path::Path;

fn recorded(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../parity/rest/golden/a")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn management() {
    let world = support::World::new("admin");
    let config = world
        .config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    let mut prediction = Prediction::new(&config).unwrap();
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let registry = Registry::new();
    set_tempdir(&registry, Some(world.root.clone()));
    let mut stores = Stores {
        cache: &registry,
        measurement: &mut measurement,
        prediction: &mut prediction,
        fs: &Fs::new(&world.root),
        folder: Some(&PyPath::new(world.text.as_bytes())),
    };
    stores.load().unwrap();
    for exchange in recorded("admin")["exchanges"].as_array().unwrap() {
        let request = &exchange["request"];
        let row = ROUTES
            .iter()
            .find(|row| row.0 == request["method"] && row.1 == request["target"])
            .unwrap();
        let reply = stores.handle(row.2).unwrap();
        let response = render_reply(reply, &ResponseModel::None, row.2).unwrap();
        let expected = &exchange["response"];
        assert_eq!(response.status, expected["status"].as_u64().unwrap() as u16);
        let actual: Value = serde_json::from_slice(&response.body).unwrap();
        let wanted: Value =
            serde_json::from_str(expected["body"]["text"].as_str().unwrap()).unwrap();
        assert_eq!(actual, wanted, "{}", row.2);
    }
    stores.compact().unwrap();
    stores.save_measurements().unwrap();
    stores.save_predictions().unwrap();
    stores.save_cache().unwrap();
    assert!(world.root.join("measurement.json").is_file());
}

/// The routes take no input from the client: a failure is one of the server.
#[test]
fn measurements_that_are_not_saved_are_reported() {
    let world = support::World::new("adminsave");
    let environ = vec![
        ("EOS_DIR".into(), world.text.clone()),
        ("EOS_CONFIG_DIR".into(), world.text.clone()),
    ];
    let config = world.config(environ, Dict::new(), &Dict::new()).unwrap();
    let mut prediction = Prediction::new(&config).unwrap();
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let registry = Registry::new();
    set_tempdir(&registry, Some(world.root.clone()));
    let missing = PyPath::new(world.root.join("missing").to_str().unwrap().as_bytes());
    let mut stores = Stores {
        cache: &registry,
        measurement: &mut measurement,
        prediction: &mut prediction,
        fs: &Fs::new(&world.root),
        folder: Some(&missing),
    };
    let mut save = || match stores.handle("fastapi_admin_database_save_post") {
        Err(Raised::Problem(problem)) => problem,
        _ => panic!("expected a problem"),
    };
    let problem = save();
    assert_eq!(problem.status, 500);
    assert_eq!(problem.title, "Error on database save");
    assert_eq!(
        problem.detail,
        "The measurements could not be saved, see the log."
    );
    // The reason goes to the log only.
    let reason = problem.cause.unwrap().message;
    assert!(
        reason.starts_with("Measurement snapshot failed"),
        "{reason}"
    );
}

#[test]
fn health_uses_the_process_start_and_the_last_run_or_now() {
    let case = recorded("health");
    let now = case["setup"]["now"].as_str().unwrap();
    let pins = Pins::new(instant_us(now).unwrap());
    with_context(pins.context(), || {
        let started = timestamp(None).unwrap();
        let start = parse_datetime("2026-09-16T08:00:00Z").unwrap();
        let reply = health(4242, &started, support::VERSION, Some(&start), None).unwrap();
        let response = render_reply(reply, &ResponseModel::None, "GET /v1/health").unwrap();
        let expected = &case["exchanges"][0]["response"];
        assert_eq!(
            String::from_utf8(response.body).unwrap(),
            expected["body"]["text"].as_str().unwrap()
        );
    });
}

#[test]
fn health_uses_the_probe_clock_and_the_current_run_start() {
    let mut ems = eos_ems::EnergyManagement::default();
    let pins = Pins::new(instant_us("2026-03-29T00:01:00Z").unwrap());
    let probe = eos_server::admin::probe(
        ems.run_times(),
        support::STAMP.into(),
        support::VERSION.into(),
        Some(pins.clone()),
        || 3600,
    );
    let read = || {
        let response = render_reply(probe().unwrap(), &ResponseModel::None, "health").unwrap();
        serde_json::from_slice::<Value>(&response.body).unwrap()
    };
    let initial = read();
    pins.set_clock(pins.now_us() + 7_200_000_000);
    let next = read();
    assert_eq!(
        initial["energy-management"]["start_datetime"],
        next["energy-management"]["start_datetime"]
    );
    assert_eq!(initial["started_at"], next["started_at"]);
    assert_ne!(
        initial["energy-management"]["last_run_datetime"],
        next["energy-management"]["last_run_datetime"]
    );
    let start = ems
        .set_start_datetime(parse_datetime("2026-03-29T02:05:00Z").unwrap(), 900)
        .unwrap();
    // The slot has started. No run result or completion callback has arrived yet.
    let during = read();
    assert_eq!(
        during["energy-management"]["start_datetime"],
        with_context(pins.context(), || timestamp(Some(&start))).unwrap()
    );
    assert_eq!(
        during["energy-management"]["last_run_datetime"],
        next["energy-management"]["last_run_datetime"]
    );
}
