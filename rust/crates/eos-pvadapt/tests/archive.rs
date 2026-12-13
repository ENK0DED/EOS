//! SQLite restart, atomic ingestion and refusal of corrupted external inputs.

use eos_coremodel::pyjson::loads;
use eos_database::sqlite3::Connection;
use eos_pvadapt::{
    error::Result,
    store::{Sample, Store},
    time::{DAY, HOUR, QUARTER, Zone, milliseconds, parse_instant},
    weather::Input,
};
use serde_json::json;
use std::{fs, path::PathBuf};

struct File(PathBuf);
impl File {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "eos-pvadapt-{}-{}.sqlite3",
            std::process::id(),
            eos_coremodel::pydantic::uuid4()
        ));
        fs::File::create_new(&path).unwrap();
        Self(path)
    }
}
impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn restart_preserves_receipts_and_freezes_day_ahead_baseline() -> Result<()> {
    let path = File::new();
    let zone = Zone::new("Europe/Berlin")?;
    let t = parse_instant("2026-10-25T10:00:00Z")?;
    let row = Sample {
        key: "pv".into(),
        time: t,
        value: Some(444.125),
        quality: "measured".into(),
    };
    {
        let mut s = Store::open(Some(&path.0))?;
        s.import_samples(std::slice::from_ref(&row), t + QUARTER)?;
        s.remember("a", t - DAY, &[(t, json!({"plant_raw_w":555.}))], &zone)?;
        s.metadata("profiles", Some(&json!({"pv":{"coefficients":[1.,0.2]}})))?;
    }
    let mut s = Store::open(Some(&path.0))?;
    s.import_samples(&[row], t + HOUR)?;
    assert_eq!(
        s.samples("pv", t, t + HOUR)?[0].available_ms,
        milliseconds(t + QUARTER)
    );
    s.remember("a", t - HOUR, &[(t, json!({"plant_raw_w":666.}))], &zone)?;
    assert_eq!(s.baselines("a", t, t + DAY)?[&t]["plant_raw_w"], 555.);
    assert_eq!(s.latest(0)?[0]["plant_raw_w"], 666.);
    assert_eq!(s.metadata("profiles", None)?["pv"]["coefficients"][1], 0.2);
    assert_eq!(
        s.daily_metrics("a", t, t + DAY, &zone)?[0]["expected_slots"],
        100
    );
    assert_eq!(s.storage_status()?["persistent"], true);
    Ok(())
}

#[test]
fn refuse_foreign_or_damaged_archive_without_overwriting_it() -> Result<()> {
    let path = File::new();
    fs::write(&path.0, [255; 512]).unwrap();
    assert!(Store::open(Some(&path.0)).is_err());
    assert_eq!(fs::read(&path.0).unwrap(), [255; 512]);
    let other = File::new();
    let mut db = Connection::connect(other.0.as_os_str().as_encoded_bytes())?;
    db.execute("CREATE TABLE unrelated(item INTEGER)", &[])?;
    drop(db);
    assert!(Store::open(Some(&other.0)).is_err());
    let own = File::new();
    drop(Store::open(Some(&own.0))?);
    let mut db = Connection::connect(own.0.as_os_str().as_encoded_bytes())?;
    db.execute("INSERT INTO latest VALUES(1,1,'bad json')", &[])?;
    drop(db);
    assert!(Store::open(Some(&own.0))?.latest(0).is_err());
    Ok(())
}

#[test]
fn failed_batch_rolls_back_prior_rows() -> Result<()> {
    let mut s = Store::open(None)?;
    assert!(
        s.remember(
            "a",
            0,
            &[(QUARTER, json!({})), (HOUR, json!(false))],
            &Zone::utc()?
        )
        .is_err()
    );
    assert_eq!(s.counts()?["forecasts"], 0);
    assert!(s.latest(0)?.is_empty());
    Ok(())
}

#[test]
fn malformed_weather_and_widely_spaced_times_never_expand_a_grid() -> Result<()> {
    let mut s = Store::open(None)?;
    for raw in [
        json!(null),
        json!({"time":1}),
        json!({"time":[null]}),
        json!({"time":["9999-12-99T10:00"]}),
        json!({"time":["2026-10-25T10:00"],"temperature_2m":[]}),
        json!({"time":["2026-10-25T10:00","2026-10-25T10:00"]}),
        json!({"time":[],"wind_speed_10m":false}),
    ] {
        let data = loads(&json!({"minutely_15":raw}).to_string()).unwrap();
        assert!(Input::receive(&data, 0, &mut s).is_err());
    }
    let data =
        loads(r#"{"minutely_15":{"time":["2200-10-01T10:00","1800-01-01T00:00"]}}"#).unwrap();
    let input = Input::receive(&data, 0, &mut s)?;
    assert_eq!(input.ends.len(), 2);
    assert!(input.ends[0] > input.ends[1]);
    Ok(())
}

#[test]
fn monthly_archive_keeps_every_hourly_issue_and_pages_public_comparisons() -> Result<()> {
    // Thirty days with a 48-hour horizon, hourly issues and quarter-hour
    // targets. Populate through SQLite so this probes reads independently.
    let path = File::new();
    drop(Store::open(Some(&path.0))?);
    let mut db = Connection::connect(path.0.as_os_str().as_encoded_bytes())?;
    db.execute(
        "WITH RECURSIVE
         targets(t) AS (SELECT 0 UNION ALL SELECT t+900000 FROM targets WHERE t<2591100000),
         leads(h) AS (SELECT 1 UNION ALL SELECT h+1 FROM leads WHERE h<48)
         INSERT INTO longforecasts
         SELECT 's',t,t/3600000*3600000-h*3600000,'{\"members\":{\"icon_d2\":{\"pv\":215.1}}}'
         FROM targets CROSS JOIN leads",
        &[],
    )?;
    db.execute(
        "WITH RECURSIVE
         targets(t) AS (SELECT 0 UNION ALL SELECT t+900000 FROM targets WHERE t<2591100000),
         leads(s) AS (SELECT 15 UNION ALL SELECT s+15 FROM leads WHERE s<120)
         INSERT INTO forecasts(signature,issue_ms,target_ms,stage,lead_minutes,payload,actual_w,updated_ms)
         SELECT 's',t-s*60000,t,s,s,'{\"signature\":\"s\",\"plant_raw_w\":205.1}',214.5,t+900000
         FROM targets CROSS JOIN leads",&[])?;
    drop(db);
    let mut store = Store::open(Some(&path.0))?;
    let mut rows = 0_i64;
    store.iter_long_rows("s", 0, 30 * DAY, |row| {
        assert_eq!(row["target_ms"], rows / 48 * 900000);
        assert_eq!(row["members"]["icon_d2"]["pv"], 215.1);
        rows += 1;
        Ok(())
    })?;
    assert_eq!(rows, 138_240);
    let end = milliseconds(30 * DAY);
    let comparisons = store.comparisons("s", 0, end, 20000, 0)?;
    assert_eq!(comparisons.len(), 20_000);
    assert_eq!(comparisons[19_999]["id"], 20_000);
    assert_eq!(store.comparisons("s", 0, end, 20000, end)?.len(), 8);
    assert_eq!(store.validation_rows("s", 0, 30 * DAY)?.len(), 23_040);
    Ok(())
}
