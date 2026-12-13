//! Change storage through configuration, save and reopen the same installation.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_data::timestamp::parse_datetime;
use eos_pydantic::value::{Dict, Value};
use eos_server::installation::Installation;

#[test]
fn enable_sqlite_without_losing_measurements_or_provider_history() {
    let w = support::World::new("rebind");
    let mut c = w
        .config(
            vec![
                ("EOS_DIR".into(), w.text.clone()),
                ("EOS_CONFIG_DIR".into(), w.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    c.set_nested_value(
        "measurement/load_emr_keys",
        &Value::List(vec![Value::from("meter")]),
    )
    .unwrap();
    let mut first = Installation::open(&c, &w.root).unwrap();
    first.stores().load().unwrap();
    let when = parse_datetime("2026-03-29T01:00:00Z").unwrap();
    first
        .measurement
        .sequence
        .update_value(&when, vec![("meter".into(), Value::Float(10.0))])
        .unwrap();
    first
        .prediction
        .provider_by_id("WeatherImport")
        .unwrap()
        .sequence
        .update_value(&when, vec![("weather_temp_air".into(), Value::Float(15.0))])
        .unwrap();
    c.set_nested_value(
        "measurement/load_emr_keys",
        &Value::List(vec![Value::from("meter"), Value::from("next")]),
    )
    .unwrap();
    first.refresh(&c).unwrap();
    assert_eq!(first.measurement.sequence.len(), 1);
    assert!(first.measurement.sequence.record_class().has_key("next"));
    c.set_nested_value("database/provider", &Value::from("SQLite"))
        .unwrap();
    first.refresh(&c).unwrap();
    assert!(first.measurement.sequence.db_enabled());
    first.stores().save().unwrap();
    drop(first);
    // Prove the reopened measurement comes from SQLite rather than the file fallback.
    let fallback = w.root.join("measurement.json");
    if fallback.exists() {
        std::fs::remove_file(fallback).unwrap();
    }
    let mut second = Installation::open(&c, &w.root).unwrap();
    second.stores().load().unwrap();
    assert_eq!(second.measurement.sequence.records().unwrap().len(), 1);
    assert_eq!(
        second
            .prediction
            .provider_by_id("WeatherImport")
            .unwrap()
            .sequence
            .records()
            .unwrap()
            .len(),
        1
    );
}
