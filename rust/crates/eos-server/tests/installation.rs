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

#[test]
fn failed_writes_keep_every_namespace_on_the_previous_database()
-> Result<(), Box<dyn std::error::Error>> {
    use eos_database::sqlite3::Connection;
    use std::{os::unix::ffi::OsStrExt, path::Path};

    let w = support::World::new("failed-rebind");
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
    live.prediction
        .provider_by_id("WeatherImport")?
        .sequence
        .update_value(&when, vec![("weather_temp_air".into(), 15.0.into())])?;

    let connect = |root: &Path| {
        Connection::connect(
            root.join("db/sqlitedatabase/data.db")
                .as_os_str()
                .as_bytes(),
        )
    };
    let mut old = connect(&w.root)?;
    old.execute(
        "CREATE TRIGGER reject_save BEFORE INSERT ON records
        WHEN NEW.namespace = 'WeatherImport' BEGIN SELECT RAISE(ABORT, 'save failed'); END",
        &[],
    )?;
    let next = w.root.join("next");
    c.set_nested_value(
        "general/data_folder_path",
        &Value::from(next.to_str().unwrap()),
    )?;
    assert!(
        live.refresh(&c)
            .unwrap_err()
            .message
            .contains("save failed")
    );
    old.execute("DROP TRIGGER reject_save", &[])?;
    assert_eq!(
        live.prediction
            .provider_by_id("WeatherImport")?
            .sequence
            .db_save_records()?,
        1
    );

    // Refuse the last provider after the measurement and all other providers prepared.
    let mut destination = connect(&next)?;
    destination.execute(
        "CREATE TABLE IF NOT EXISTS metadata (namespace TEXT PRIMARY KEY, value BLOB)",
        &[],
    )?;
    destination.execute(
        "CREATE TRIGGER reject_metadata BEFORE INSERT ON metadata
        WHEN NEW.namespace = 'PresenceHistory' BEGIN SELECT RAISE(ABORT, 'metadata failed'); END",
        &[],
    )?;
    assert!(
        live.refresh(&c)
            .unwrap_err()
            .message
            .contains("metadata failed")
    );
    let check_paths = |live: &mut Installation, root: &Path| -> eos_data::Result<()> {
        let expected = root.join("db/sqlitedatabase");
        let check = |stats: Value| {
            let Value::Dict(stats) = stats else {
                panic!("missing stats")
            };
            assert_eq!(
                stats.get_str("path").unwrap().str(),
                expected.to_str().unwrap()
            );
        };
        check(live.measurement.sequence.db_get_stats()?);
        let ids: Vec<_> = live
            .prediction
            .provider_ids()
            .into_iter()
            .map(str::to_owned)
            .collect();
        for id in ids {
            check(
                live.prediction
                    .provider_by_id(&id)?
                    .sequence
                    .db_get_stats()?,
            );
        }
        Ok(())
    };
    check_paths(&mut live, &w.root)?;
    live.measurement
        .sequence
        .update_value(&when, vec![("meter".into(), 12.0.into())])?;
    destination.execute("DROP TRIGGER reject_metadata", &[])?;
    live.refresh(&c)?;
    check_paths(&mut live, &next)?;
    live.stores().save_database()?;
    drop(live);
    for root in [&w.root, &next] {
        c.set_nested_value(
            "general/data_folder_path",
            &Value::from(root.to_str().unwrap()),
        )?;
        let mut reopened = Installation::open(&c, &w.root)?;
        let meter = reopened
            .measurement
            .sequence
            .key_to_value("meter", &when, None)?;
        assert!(eos_pydantic::value::py_eq(&meter, &12.0.into()));
        let weather = reopened
            .prediction
            .provider_by_id("WeatherImport")?
            .sequence
            .key_to_value("weather_temp_air", &when, None)?;
        assert!(eos_pydantic::value::py_eq(&weather, &15.0.into()));
    }
    Ok(())
}
