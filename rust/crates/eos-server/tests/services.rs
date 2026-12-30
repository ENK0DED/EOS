//! The EMS must share its providers with REST and post notifications off the worker.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_adapter::Adapter;
use eos_cache::coreabc::Registry;
use eos_data::{measurement::Measurement, timestamp::parse_datetime};
use eos_ems::{Services, Stage};
use eos_http::log::{Level, LogRecord, MemoryLog};
use eos_prediction::Prediction;
use eos_pydantic::value::{Dict, Value};
use eos_requests::fixtures::{Fixture, Fixtures};
use eos_server::services::{Connections, Notifications, RunChanges, broker_log};
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[test]
fn refresh_and_read_share_the_public_registry() {
    let w = support::World::new("services");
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
    config
        .set_nested_value("elecprice/provider", &Value::from("ElecPriceFixed"))
        .unwrap();
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let mut prediction = Prediction::new(&config).unwrap();
    eos_liveprices::register(&mut prediction, None).unwrap();
    eos_solar::register(&mut prediction).unwrap();
    let url = "http://house.invalid:8123/api/states/sensor.interval";
    let refused = br#"{"message": "Entity not found."}"#;
    let transport = Arc::new(Fixtures::new(vec![Fixture::reply(
        "GET", url, 404, refused,
    )]));
    let log = Arc::new(MemoryLog::default());
    let monitor = eos_server::monitor::Monitor::default();
    let mut connections = Connections {
        monitor: monitor.clone(),
        adapter: Adapter::new(
            None,
            Arc::new(eos_mqtt::Unreachable::default()),
            Arc::new(|_, _| {}),
        ),
        cache: Arc::new(Registry::new()),
        transport: transport.clone(),
        notifications: Notifications::with_sender(log.clone(), monitor, |_| Err(String::new()))
            .unwrap(),
        log: log.clone(),
        wait: |_| panic!("unexpected retry"),
    };
    let mut changes = RunChanges::default();
    let mut run = changes.track(&mut prediction, &mut connections);
    let start = parse_datetime("2026-03-29T01:00:00Z").unwrap();
    run.update_prediction_with_config(&config, &start, &mut measurement, false, false)
        .unwrap();
    let series = run
        .raw_series_with_config(&config, "elecprice_marketprice_wh")
        .unwrap()
        .unwrap();
    // An empty schedule covers the default horizon of 48 hours.
    assert_eq!(series.records.len(), 192);
    assert_eq!(series.records[1].0 - series.records[0].0, 900_000_000_000);
    assert_eq!(
        prediction
            .provider_by_id("ElecPriceFixed")
            .unwrap()
            .sequence
            .len(),
        192
    );
    assert!(transport.outgoing().is_empty());
    prediction
        .set_updater("ElecPriceFixed", |_| {
            Err(eos_data::DataError::value("private"))
        })
        .unwrap();
    let mut changes = RunChanges::default();
    let mut run = changes.track(&mut prediction, &mut connections);
    let (result, entries) = eos_log::capture(eos_log::Level::Warning, || {
        run.update_prediction_with_config(&config, &start, &mut measurement, false, false)
    });
    result.unwrap_err();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].level, eos_log::Level::Error);
    let failure = "Provider ElecPriceFixed fails on update";
    assert!(entries[0].message.starts_with(failure));
    config
        .set_nested_value("elecprice/provider", &Value::None)
        .unwrap();
    // Stub the rest of the registry so a forced pass cannot fetch or retry.
    for id in run
        .prediction
        .provider_ids()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        if id != "ElecPriceFixed" {
            run.prediction.set_updater(&id, |_| Ok(())).unwrap();
        }
    }
    let (result, entries) = eos_log::capture(eos_log::Level::Warning, || {
        run.update_prediction_with_config(&config, &start, &mut measurement, true, true)
    });
    result.unwrap();
    assert!(!entries.is_empty());
    assert!(
        entries
            .iter()
            .all(|e| e.level == eos_log::Level::Warning && e.message.starts_with(failure))
    );
    let settings = Dict::from_str_pairs(vec![
        ("base_url".into(), Value::from("http://house.invalid:8123")),
        ("token".into(), Value::from("test-only")),
        (
            "config_entity_ids".into(),
            Value::Dict(Dict::from_str_pairs(vec![(
                "ems/interval".into(),
                Value::from("sensor.interval"),
            )])),
        ),
    ]);
    for (key, value) in [
        ("provider", Value::List(vec![Value::from("HomeAssistant")])),
        ("homeassistant", Value::Dict(settings)),
    ] {
        config
            .set_nested_value(&format!("adapter/{key}"), &value)
            .unwrap();
    }
    // The log names the entity and the module of the reference.
    let (result, entries) = eos_log::capture(eos_log::Level::Warning, || {
        broker_log()(eos_adapter::Severity::Warning, "MQTT disconnected");
        let stage = Stage::DataAcquisition;
        run.adapter_mut(&mut config, stage, &start, &start, &mut measurement, None)
    });
    result.unwrap();
    let entries: Vec<_> = entries
        .iter()
        .map(|e| (e.level, e.module, e.message.as_str()))
        .collect();
    assert_eq!(
        entries,
        [
            (eos_log::Level::Warning, "adapter.mqtt", "MQTT disconnected"),
            (
                eos_log::Level::Error,
                "adapter.homeassistant",
                "Failed to read sensor.interval: {\"message\": \"Entity not found.\"}"
            ),
        ]
    );
    assert!(log.take().is_empty());
}

#[test]
fn notifications_report_each_failure_streak_once() {
    let log = Arc::new(MemoryLog::default());
    let (observed, received) = mpsc::channel();
    let notifications = Notifications::with_sender(log.clone(), Default::default(), move |r| {
        assert_eq!(r.method.as_deref(), Some("POST"));
        assert_eq!(r.headers[0].1, "application/json");
        let body: serde_json::Value = serde_json::from_slice(r.data.as_ref().unwrap()).unwrap();
        observed.send(body["event"].clone()).unwrap();
        if r.url.ends_with("/ok") {
            Ok(())
        } else {
            Err("HTTP Error 500: Oh".to_owned())
        }
    })
    .unwrap();
    for suffix in ["fail", "fail", "ok", "ok"] {
        let url = format!("https://example.invalid/{suffix}");
        notifications
            .submit(
                &url,
                &serde_json::json!({"event": "optimization_completed"}),
            )
            .unwrap();
    }
    for _ in 0..4 {
        assert_eq!(
            received.recv_timeout(Duration::from_secs(3)).unwrap(),
            "optimization_completed"
        );
    }
    let entries = log.take();
    let subject = "Optimization notification to https://example.invalid";
    assert_eq!(
        entries,
        [
            LogRecord::loguru(
                Level::Warning,
                &format!("{subject}/fail failed: HTTP Error 500: Oh")
            ),
            LogRecord::loguru(Level::Info, &format!("{subject}/ok works again.")),
        ]
    );
}
