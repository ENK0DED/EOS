//! SQLite restart, atomic ingestion and refusal of corrupted external inputs.

use eos_coremodel::pyjson::loads;
use eos_database::sqlite3::Connection;
use eos_pvadapt::{
    error::Result,
    learning::{model_status, models, responses},
    quality::{Observation, Observations},
    settings::Config,
    store::{Sample, Store},
    time::{DAY, HOUR, MINUTE, QUARTER, Stamp, Us, Zone, milliseconds, parse_instant},
    weather::Input,
};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::{Value, json};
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
fn reading_alone_changes_and_creates_no_file() -> Result<()> {
    // Characters with a meaning in a URI are part of the name.
    let folder = std::env::temp_dir().join(format!(
        "eos-pvadapt-read ?#%41ä-{}",
        eos_coremodel::pydantic::uuid4()
    ));
    fs::create_dir(&folder).unwrap();
    let path = folder.join("archive.sqlite3");
    let names = || fs::read_dir(&folder).unwrap().count();
    assert!(Store::open_read_only(&path).is_err());
    assert_eq!(names(), 0);

    fs::write(&path, "").unwrap();
    assert!(Store::open_read_only(&path)?.is_none());
    assert_eq!((names(), fs::metadata(&path).unwrap().len()), (1, 0));

    let status = json!({"state":"active"});
    let mut store = Store::open(Some(&path))?;
    store.metadata("status", Some(&status))?;
    // What a crash leaves: the status is in the write-ahead log alone.
    let log = |path: &std::path::Path| path.with_extension("sqlite3-wal");
    let crashed = folder.join("crashed.sqlite3");
    fs::copy(&path, &crashed).unwrap();
    fs::copy(log(&path), log(&crashed)).unwrap();
    assert!(fs::metadata(log(&crashed)).unwrap().len() > 0);
    let mut read = Store::open_read_only(&crashed)?.unwrap();
    assert_eq!(read.metadata("status", None)?, status);
    drop(read);
    drop(store);

    fs::remove_file(&crashed).unwrap();
    for name in ["crashed.sqlite3-wal", "crashed.sqlite3-shm"] {
        let _ = fs::remove_file(folder.join(name));
    }
    let before = fs::read(&path).unwrap();
    let mut read = Store::open_read_only(&path)?.unwrap();
    assert_eq!(read.metadata("status", None)?, status);
    assert!(read.metadata("status", Some(&json!({}))).is_err());
    assert_eq!((names(), fs::read(&path).unwrap()), (1, before));
    drop(read);

    fs::write(&path, [255; 512]).unwrap();
    assert!(Store::open_read_only(&path).is_err());
    fs::remove_dir_all(&folder).unwrap();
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
fn large_archive_keeps_every_hourly_issue() -> Result<()> {
    // Forty-five days with a 48-hour horizon, hourly issues and quarter-hour
    // targets. Populate through SQLite so this probes reads independently.
    let path = File::new();
    drop(Store::open(Some(&path.0))?);
    let mut db = Connection::connect(path.0.as_os_str().as_encoded_bytes())?;
    db.execute(
        "WITH RECURSIVE
         targets(t) AS (SELECT 0 UNION ALL SELECT t+900000 FROM targets WHERE t<3887100000),
         leads(h) AS (SELECT 1 UNION ALL SELECT h+1 FROM leads WHERE h<48)
         INSERT INTO longforecasts
         SELECT 's',t,t/3600000*3600000-h*3600000,
                json_object('issued_ms', t-h*3600000, 'response_version', 2,
                            'planes', json('{\"pv\":{\"calibrated\":220,\"solar\":215,\"weather\":210,\"sky\":350}}'),
                            'members', json('{\"icon_d2\":{\"pv\":215.1}}'))
         FROM targets CROSS JOIN leads",
        &[],
    )?;
    drop(db);
    let mut store = Store::open(Some(&path.0))?;
    let mut rows = 0_i64;
    store.iter_long_rows("s", 0, 45 * DAY, |row| {
        assert_eq!(row["target_ms"], rows / 48 * 900000);
        assert_eq!(
            row["issued_ms"],
            rows / 48 * 900000 - (48 - rows % 48) * 3600000
        );
        assert_eq!(row["members"]["icon_d2"]["pv"], 215.1);
        rows += 1;
        Ok(())
    })?;
    assert_eq!(rows, 207_360);
    Ok(())
}

#[test]
fn monthly_archive_pages_public_comparisons() -> Result<()> {
    let path = File::new();
    drop(Store::open(Some(&path.0))?);
    let mut db = Connection::connect(path.0.as_os_str().as_encoded_bytes())?;
    db.execute(
        "WITH RECURSIVE
         targets(t) AS (SELECT 0 UNION ALL SELECT t+900000 FROM targets WHERE t<2591100000),
         leads(s) AS (SELECT 15 UNION ALL SELECT s+15 FROM leads WHERE s<120)
         INSERT INTO forecasts(signature,issue_ms,target_ms,stage,lead_minutes,payload,actual_w,updated_ms)
         SELECT 's',t-s*60000,t,s,s,'{\"signature\":\"s\",\"plant_raw_w\":205.1}',214.5,t+900000
         FROM targets CROSS JOIN leads",&[])?;
    drop(db);
    let mut store = Store::open(Some(&path.0))?;
    let end = milliseconds(30 * DAY);
    let comparisons = store.comparisons("s", 0, end, 20000, 0)?;
    assert_eq!(comparisons.len(), 20_000);
    assert_eq!(comparisons[19_999]["id"], 20_000);
    assert_eq!(store.comparisons("s", 0, end, 20000, end)?.len(), 8);
    assert_eq!(store.validation_rows("s", 0, 30 * DAY)?.len(), 23_040);
    Ok(())
}

fn config(learning: i64, validation: i64) -> Result<Config> {
    let settings = json!({
        "weather_models": ["icon_d2"], "weather_response_enabled": true,
        "learning_days": learning, "validation_days": validation, "archive_retention_days": 365
    });
    Config::from_dumps(
        50., 10., "Europe/Berlin",
        &loads(&settings.to_string()).unwrap(),
        &[loads(r#"{"measurement_key":"pv","peakpower":1.0}"#).unwrap()],
        &loads(r#"{"pv":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":900}}"#).unwrap(),
    )
}

fn status_at(store: &mut Store, config: &Config, now: Us) -> Result<Value> {
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
    with_context(context, || model_status(store, config))
}

#[test]
fn automatic_fit_keeps_learning_and_local_validation_targets() -> Result<()> {
    let now = parse_instant("2026-10-26T11:00:00Z")?;
    let zone = Zone::new("Europe/Berlin")?;
    let issue = Stamp::new(now, zone.clone());
    // The local validation window includes the autumn 25-hour day.
    let local_start = parse_instant("2026-10-15T22:00:00Z")?;
    for (learning, validation, start) in [(7, 10, local_start), (14, 3, now - 14 * DAY)] {
        let c = config(learning, validation)?;
        let sig = c.signature(&Value::Null)?;
        let mut s = Store::open(None)?;
        for target in [start - QUARTER, start, now + DAY] {
            s.remember_long(&sig, target - 48 * HOUR, &[(target, json!({}))])?;
        }
        for target in [now - 33 * DAY, now - 30 * DAY] {
            s.remember_long("inactive", target - HOUR, &[(target, json!({}))])?;
        }
        // Short history retains the separately configured lifetime.
        s.remember(&sig, start - HOUR, &[(start - QUARTER, json!({}))], &zone)?;
        models(&mut s, &c, &sig, &issue)?;
        let status = status_at(&mut s, &c, now)?;
        assert_eq!(status["usable_days"], 0);
        let archive = &status["archive"];
        assert_eq!(archive["longforecasts"], 2);
        assert_eq!(archive["forecasts"], 1);
        assert_eq!(s.counts()?["longforecasts"], 3);
        let mut targets = Vec::new();
        s.iter_long_rows(&sig, start - DAY, now + 2 * DAY, |row| {
            targets.push(row["target_ms"].as_i64().unwrap());
            Ok(())
        })?;
        assert_eq!(targets, [milliseconds(start), milliseconds(now + DAY)]);
    }
    Ok(())
}

#[test]
fn response_winners_cross_pages_and_keep_only_one_vote_per_target_and_lead() -> Result<()> {
    let c = config(7, 7)?;
    let sig = c.signature(&Value::Null)?;
    let now = parse_instant("2026-08-03T10:00:00Z")?;
    let issue = Stamp::new(now, Zone::new("Europe/Berlin")?);
    let mut store = Store::open(None)?;
    let mut points = Vec::new();
    // Three unmatched issues put the third target's 16h and 14h issues
    // on opposite sides of the page boundary (3 + 2 * 46 + 33 = 128).
    for lead in 1..=3 {
        store.remember_long(
            &sig,
            now - 2 * DAY - lead * HOUR,
            &[(now - 2 * DAY, json!({}))],
        )?;
    }
    for i in 0..=4 {
        let t = now - DAY + i * QUARTER;
        points.push(Sample {
            key: "pv".into(),
            time: t,
            value: Some(300.),
            quality: "measured".into(),
        });
        if i == 4 {
            break;
        }
        for lead in 1..=48 {
            // Omit both nearest 4h and 15h issues. The earlier issue wins
            // each tie, including across the page ending at row 128.
            if lead == 4 || lead == 15 {
                continue;
            }
            let value = json!({
                "response_version":2,
                "planes":{"pv":{"calibrated":300+lead,"solar":300,"weather":310,"sky":500}},
                "members":{"icon_d2":{"pv":320}}
            });
            store.remember_long(&sig, t - lead * HOUR, &[(t, value)])?;
        }
    }
    store.import_samples(&points, now)?;
    let fit = models(&mut store, &c, &sig, &issue)?;
    let result = responses(&mut store, &c, &sig, &issue, &fit)?;
    for (bucket, mae) in [("2-6h", 5.), ("6-24h", 16.), ("24-48h", 36.)] {
        let selection = &result["selection"]["reference"][bucket];
        assert_eq!(selection["samples"], 4);
        assert_eq!(selection["mae_w"]["calibrated"], mae);
        assert_eq!(result["weather"][bucket]["samples"], 4);
    }
    Ok(())
}

#[test]
fn incompatible_archive_is_refused_without_modifying_it() -> Result<()> {
    let path = File::new();
    drop(Store::open(Some(&path.0))?);
    let mut db = Connection::connect(path.0.as_os_str().as_encoded_bytes())?;
    db.execute("DROP TABLE accuracy", &[])?;
    drop(db);
    assert!(Store::open(Some(&path.0)).is_err());
    let mut db = Connection::connect(path.0.as_os_str().as_encoded_bytes())?;
    assert!(
        db.execute("SELECT 1 FROM sqlite_schema WHERE name='accuracy'", &[])?
            .is_empty()
    );
    Ok(())
}

#[test]
fn paired_accuracy_survives_prune_reset_and_restart() -> Result<()> {
    let path = File::new();
    let mut store = Store::open(Some(&path.0))?;
    let c = config(21, 7)?;
    let sig = c.signature(&Value::Null)?;
    let zone = Zone::utc()?;
    let first = parse_instant("2026-03-01T10:00:00Z")?;
    let last = first + DAY;
    let now = last + HOUR;
    let mut obs = Observations::new();
    for (target, raw, adaptive, actual) in [
        (first, 150., Some(112.), 100.),
        (first + QUARTER, 200., Some(109.), 100.),
        (first + 2 * QUARTER, 200., None, 100.),
        (first + 3 * QUARTER, 50., Some(100.), 50.),
        (last, 130., Some(106.), 100.),
    ] {
        let prediction = json!({"plant_raw_w":raw, "plant_adaptive_w":adaptive});
        store.remember(&sig, target - QUARTER, &[(target, prediction)], &zone)?;
        obs.insert(
            target,
            Observation {
                actual: Some(actual),
                available: Some(target + QUARTER),
                ..Default::default()
            },
        );
    }
    for (signature, lead) in [(&sig[..], HOUR), ("other", QUARTER)] {
        store.remember(
            signature,
            first - lead,
            &[(first, json!({"plant_raw_w":200.,"plant_adaptive_w":101.}))],
            &zone,
        )?;
    }
    store.resolve("other", &obs, now)?;
    store.resolve(&sig, &obs, now)?;
    store.resolve(&sig, &obs, now + MINUTE)?;
    let before = status_at(&mut store, &c, now)?;
    assert!(before["usable_days"].is_null());
    assert_eq!(before["archive"]["forecasts"], 6);
    assert_eq!(before["archive"]["baselines"], 5);
    assert!(before["archive"]["bytes"].as_i64().unwrap() > 0);
    assert_eq!(before["accuracy_window_days"], 730);
    let accuracy = &before["accuracy"];
    assert_eq!(
        *accuracy,
        json!([
            {"horizon_minutes":15,"n":3,"days":2,"adaptive_mae_w":9.,"raw_mae_w":60.,
             "target_from_ms":milliseconds(first),"target_until_ms":milliseconds(last)},
            {"horizon_minutes":60,"n":1,"days":1,"adaptive_mae_w":1.,"raw_mae_w":100.,
             "target_from_ms":milliseconds(first),"target_until_ms":milliseconds(first)}
        ])
    );
    assert_eq!(
        status_at(&mut store, &c, now - MINUTE)?["accuracy"],
        json!([])
    );
    drop(store);
    let mut store = Store::open(Some(&path.0))?;
    assert_eq!(status_at(&mut store, &c, now)?["accuracy"], *accuracy);
    // A rolling cutoff inside the first day must leave it intact for
    // late references. Otherwise a single edit would shrink its summary.
    store.prune(first + 31 * DAY + QUARTER, 31)?;
    assert_eq!(status_at(&mut store, &c, now)?["archive"]["forecasts"], 6);
    let later = now + 400 * DAY;
    store.prune(later, 365)?;
    store.prune(later, 365)?;
    store.reset_models()?;
    drop(store);
    let mut store = Store::open(Some(&path.0))?;
    let after = status_at(&mut store, &c, later)?;
    assert_eq!(after["archive"]["forecasts"], 0);
    assert_eq!(after["accuracy"], *accuracy);
    assert_eq!(
        after["archive"]["bytes"],
        fs::metadata(&path.0).unwrap().len()
    );
    store.prune(first + 730 * DAY, 365)?;
    let partial = status_at(&mut store, &c, first + 730 * DAY)?;
    assert_eq!(partial["accuracy"][0]["n"], 1);
    assert_eq!(partial["accuracy"][0]["adaptive_mae_w"], 6.);
    assert_eq!(partial["accuracy"].as_array().unwrap().len(), 1);
    store.prune(last + 730 * DAY, 365)?;
    assert_eq!(status_at(&mut store, &c, later)?["accuracy"], json!([]));
    Ok(())
}

#[test]
fn late_reference_replaces_provisional_error_without_counting_twice() -> Result<()> {
    let mut s = Store::open(None)?;
    let c = config(21, 7)?;
    let sig = c.signature(&Value::Null)?;
    let target = parse_instant("2026-03-02T10:00:00Z")?;
    s.remember(
        &sig,
        target - QUARTER,
        &[(target, json!({"plant_raw_w":210.,"plant_adaptive_w":120.}))],
        &Zone::utc()?,
    )?;
    let mut obs = Observations::from([(
        target,
        Observation {
            actual: Some(100.),
            available: Some(target + HOUR),
            ..Default::default()
        },
    )]);
    s.resolve(&sig, &obs, target + QUARTER)?;
    assert_eq!(
        status_at(&mut s, &c, target + QUARTER)?["accuracy"],
        json!([])
    );
    s.resolve(&sig, &obs, target + HOUR)?;
    assert_eq!(
        status_at(&mut s, &c, target + HOUR)?["accuracy"][0]["adaptive_mae_w"],
        20.
    );
    let r = obs.get_mut(&target).unwrap();
    r.reference = Some(80.);
    r.actual = Some(140.);
    r.available = Some(target + 2 * HOUR);
    s.resolve(&sig, &obs, target + 2 * HOUR)?;
    let revised = status_at(&mut s, &c, target + 2 * HOUR)?;
    assert_eq!(revised["accuracy"][0]["n"], 1);
    assert_eq!(revised["accuracy"][0]["raw_mae_w"], 70.);
    Ok(())
}
