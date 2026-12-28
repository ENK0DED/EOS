//! Storage paths and persistence are selected once per server process.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_data::timestamp::parse_datetime;
use eos_pydantic::value::{Dict, Value};
use eos_server::installation::Installation;

#[test]
fn editing_the_path_does_not_move_history_or_redirect_pending_writes()
-> Result<(), Box<dyn std::error::Error>> {
    let w = support::World::new("storage-restart");
    let mut c = w.config(
        vec![
            ("EOS_DIR".into(), w.text.clone()),
            ("EOS_CONFIG_DIR".into(), w.text.clone()),
        ],
        Dict::new(),
        &Dict::new(),
    )?;
    c.set_nested_value("database/provider", &Value::from("SQLite"))?;
    c.set_nested_value(
        "measurement/load_emr_keys",
        &Value::List(vec!["meter".into()]),
    )?;
    let mut live = Installation::open(&c, &w.root)?;
    let when = parse_datetime("2026-03-29T01:00:00Z")?;
    live.measurement
        .sequence
        .update_value(&when, vec![("meter".into(), 10.0.into())])?;
    let next = w.root.join("next");
    c.set_nested_value(
        "general/data_folder_path",
        &Value::from(next.to_str().unwrap()),
    )?;
    c.set_nested_value(
        "measurement/load_emr_keys",
        &Value::List(vec!["meter".into(), "new".into()]),
    )?;
    live.refresh(&c)?;
    assert!(live.measurement.sequence.record_class().has_key("new"));
    live.prediction
        .provider_by_id("WeatherImport")?
        .sequence
        .update_value(&when, vec![("weather_temp_air".into(), 15.0.into())])?;
    live.stores().save_predictions()?;
    live.stores().save_measurements()?;
    drop(live);
    assert!(!next.join("db").exists());

    // A restart uses the new directory, without copying records between them.
    let mut fresh = Installation::open(&c, &w.root)?;
    assert!(fresh.measurement.sequence.db_enabled());
    assert!(fresh.measurement.sequence.records()?.is_empty());
    assert!(
        fresh
            .prediction
            .provider_by_id("WeatherImport")?
            .sequence
            .records()?
            .is_empty()
    );
    c.set_nested_value("database/provider", &Value::from("NoDB"))?;
    fresh.refresh(&c)?;
    assert!(fresh.measurement.sequence.db_enabled());
    drop(fresh);
    let disabled = Installation::open(&c, &w.root)?;
    assert!(!disabled.measurement.sequence.db_enabled());

    c.set_nested_value("database/provider", &Value::from("SQLite"))?;
    c.set_nested_value("general/data_folder_path", &Value::from(w.text.clone()))?;
    let mut old = Installation::open(&c, &w.root)?;
    let meter = old
        .measurement
        .sequence
        .key_to_value("meter", &when, None)?;
    assert!(eos_pydantic::value::py_eq(&meter, &10.0.into()));
    let weather = old
        .prediction
        .provider_by_id("WeatherImport")?
        .sequence
        .key_to_value("weather_temp_air", &when, None)?;
    assert!(eos_pydantic::value::py_eq(&weather, &15.0.into()));
    Ok(())
}
