//! DatabaseRecordProtocolMixin bookkeeping and data conversion limits.
mod common;
use common::{datetime, parity_record};
use eos_data::sequence::{CACHE_ROWS, DataSequence, SeriesQuery};
use eos_data::store::{MemoryStore, RecordStore};
use eos_data::timestamp::DbTimestamp;
use eos_data::{resample, series::Column};
use eos_pydantic::value::{Value, py_eq};

use eos_core::pathlib::Fs;
use eos_data::{
    measurement::Measurement,
    provider::ProviderBase,
    quality::{MeasurementSample, SampleQuality, SampleStatus},
    sequence::SequenceSettings,
    settings::measurement_settings,
    store::DatabaseStore,
    timestamp::{Bound, datetime_utc, instant_us},
};
use eos_database::{
    backend::DatabaseConfig,
    database::{Database, DatabaseEnv},
    pickle::{self, Value as Pickled},
    records::Storage,
    settings::database_common_settings,
};
use eos_pydantic::model::model_validate;
use std::path::PathBuf;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The errors that `f` logs.
fn errors<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let (result, entries) = eos_log::capture(eos_log::Level::Error, f);
    (result, entries.into_iter().map(|e| e.message).collect())
}

#[test]
fn persisted_cutoff_and_deletion_only_save() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = MemoryStore::new();
    let mut source = DataSequence::new(parity_record(None), "meter");
    let at = datetime("2024-01-01T00:02Z", "UTC")?;
    let last = datetime("2024-01-01T05:02Z", "UTC")?;
    for dt in [&at, &last] {
        source.update_value(dt, vec![("power_w".into(), Value::Float(5.5))])?;
    }
    let class = source.record_class().clone();
    let rows = source
        .records()?
        .iter()
        .zip([&at, &last])
        .map(|(r, t)| Ok((DbTimestamp::from_datetime(t)?, class.dump(r)?)))
        .collect::<eos_data::Result<_>>()?;
    store.save_records("meter", rows)?;
    store.set_metadata("meter", "last_compact_cutoff_900", "20240101T030000Z")?;
    let mut seq = DataSequence::new(class, "meter").with_store(Box::new(store));
    assert!(seq.load()?);
    assert!(!seq.load()?);
    assert_eq!(seq.db_compact(None)?, 0);
    assert_eq!(seq.delete_by_datetime(Some(&at), Some(&last))?, 1);
    assert_eq!(seq.db_save_records()?, 1);
    assert!(!seq.save()?);
    assert!(!seq.load()?);
    assert_eq!(seq.len(), 1);
    Ok(())
}

#[test]
fn oversized_and_invalid_grids_are_refused_before_allocation() {
    assert!(resample::bin_edges(0, resample::MAX_BINS, 1, 0).is_err());
    assert!(resample::bin_edges(0, 100, 0, 0).is_err());
    assert!(resample::bin_edges(i64::MIN, i64::MAX, 1, 0).is_err());
    assert!(resample::mean(&[0], &Column::Float(vec![1.0, 2.0]), 1, 0).is_err());
}

#[test]
fn deeply_nested_import_is_refused() {
    let text = format!("{}0{}", "[".repeat(5000), "]".repeat(5000));
    let mut seq = DataSequence::new(parity_record(None), "meter");
    assert!(seq.import_from_json(&text, &Default::default()).is_err());
    assert!(seq.load_json(&text).is_err());
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("eos-data-{}", eos_coremodel::pydantic::uuid4()));
        std::fs::create_dir(&path).expect("temporary folder");
        Self(path)
    }

    fn env(&self, provider: &str) -> DatabaseEnv {
        DatabaseEnv {
            data_folder_path: self.0.join("data"),
            database: DatabaseConfig {
                provider: Some(provider.into()),
                keep_duration_h: Some(2),
                batch_size: 2,
                ..DatabaseConfig::default()
            },
        }
    }
}

#[test]
fn local_storage_uses_wal_and_preserves_a_readers_snapshot() -> TestResult {
    use eos_database::sqlite3::SqlValue;
    let folder = Folder::new();
    let db = DatabaseStore::new(folder.env("SQLite"))?;
    let mut reader = sqlite_connection(&folder)?;
    assert_eq!(
        reader.execute("PRAGMA journal_mode", &[])?,
        [vec![SqlValue::Text("wal".into())]]
    );
    reader.enable_local_wal()?;
    assert_eq!(
        reader.execute("PRAGMA synchronous", &[])?,
        [vec![SqlValue::Int(2)]]
    );
    let query = "SELECT COUNT(*) FROM records";
    reader.execute("BEGIN", &[])?;
    let before = reader.execute(query, &[])?;
    let mut writer = provider(&db)?;
    writer.update_value(
        &datetime("2025-01-01T00:00Z", "UTC")?,
        vec![("power_w".into(), 1.0.into())],
    )?;
    writer.db_save_records()?;
    assert_eq!(reader.execute(query, &[])?, before);
    reader.rollback()?;
    assert_ne!(reader.execute(query, &[])?, before);
    db.close()?;
    reader.execute("PRAGMA journal_mode=DELETE", &[])?;
    drop(reader);
    assert_eq!(writer.db_count_records()?, 1);
    let mut reader = sqlite_connection(&folder)?;
    assert_eq!(
        reader.execute("PRAGMA journal_mode", &[])?,
        [vec![SqlValue::Text("wal".into())]]
    );
    Ok(())
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn model(class: &std::sync::Arc<eos_pydantic::schema::ModelClass>, text: &str) -> Value {
    let input = eos_coremodel::pyjson::loads(text).expect("json");
    model_validate(class, &input, None).expect("valid settings")
}

fn meter() -> Value {
    model(measurement_settings(), r#"{"load_emr_keys":["meter"]}"#)
}

fn measurement(db: &DatabaseStore) -> eos_data::Result<Measurement> {
    let mut m = Measurement::with_settings(
        &meter(),
        &[],
        db.sequence_settings(Some("Europe/Berlin".into())),
    )?;
    m.sequence = m
        .sequence
        .with_store(db.store("Measurement")?.expect("enabled"));
    Ok(m)
}

fn provider(db: &DatabaseStore) -> eos_data::Result<DataSequence> {
    Ok(ProviderBase::new("LoadImport", parity_record(None))
        .sequence
        .with_store(db.store("LoadImport")?.expect("enabled")))
}

/// tests/test_weatherimport.py: an import replaces numbers and text that are not loaded from
/// the database yet.
#[test]
fn an_import_after_a_restart_drops_the_stored_values_it_covers() -> TestResult {
    let folder = Folder::new();
    let start = datetime("2024-01-01T00:00Z", "UTC")?;
    let import = |seq: &mut DataSequence, step: &str, power: &str, label: &str, n: usize| {
        let list = |item: &str| vec![item; n].join(",");
        let text = format!(
            r#"{{"start_datetime":"2024-01-01T00:00:00Z","interval":"{step}","power_w":[{}],"label":[{}]}}"#,
            list(power),
            list(label)
        );
        let options = eos_data::import::ImportOptions {
            replace_covered: true,
            ..Default::default()
        };
        seq.import_from_json(&text, &options)
    };
    let mut seq = provider(&DatabaseStore::new(folder.env("SQLite"))?)?;
    import(&mut seq, "15 minutes", "1.0", r#""snow""#, 24)?;
    seq.save()?;
    drop(seq);

    let mut seq = provider(&DatabaseStore::new(folder.env("SQLite"))?)?;
    assert_eq!(seq.len(), 0);
    import(&mut seq, "1 hour", "5.0", r#""rain""#, 4)?;
    seq.save()?;
    drop(seq);

    let mut seq = provider(&DatabaseStore::new(folder.env("SQLite"))?)?;
    let (dates, power) = seq.key_to_lists("power_w", None, None, true)?;
    let expected: Vec<i64> = (0..4)
        .map(|h| h * 60)
        .chain((16..24).map(|q| q * 15))
        .collect();
    let minutes = dates
        .iter()
        .map(|dt| Ok((instant_us(dt)? - instant_us(&start)?) / 60_000_000))
        .collect::<eos_data::Result<Vec<_>>>()?;
    assert_eq!(minutes, expected);
    assert!(power[..4].iter().all(|v| py_eq(v, &Value::Float(5.0))));
    let (_, label) = seq.key_to_lists("label", None, None, true)?;
    assert_eq!(label.len(), 12);
    assert!(py_eq(&label[3], &"rain".into()) && py_eq(&label[4], &"snow".into()));
    Ok(())
}

#[test]
fn live_settings_preserve_history_warnings_and_pending_writes() -> TestResult {
    let dir = Folder::new();
    let env = dir.env("SQLite");
    let store = DatabaseStore::new(env.clone())?;
    let t = datetime("2026-03-29T01:02Z", "UTC")?;
    let updated = model(
        measurement_settings(),
        r#"{"load_emr_keys":["meter","aux"],"channels":{"presence":{"quantity":"presence","unit":"1"}}}"#,
    );
    for enabled in [false, true] {
        let mut m = if enabled {
            measurement(&store)?
        } else {
            Measurement::new(&meter(), &[])?
        };
        m.sequence
            .update_value(&t, vec![("meter".into(), 5.0.into())])?;
        assert!(m.report_conversion_failure("test", "failed"));
        let settings = SequenceSettings {
            timezone: Some("Europe/Berlin".into()),
            keep_duration_h: Some(48),
            autosave_interval_sec: Some(20),
        };
        m.reconfigure(&updated, &["soc".into()], settings)?;
        assert!(!m.report_conversion_failure("test", "failed"));
        assert!(m.sequence.record_keys().contains(&"soc".into()));
        m.measurement_channel("aux")?;
        m.import_samples(&[MeasurementSample {
            key: "presence".into(),
            value: Some(1.0),
            date_time: t.clone(),
            quality: SampleQuality::default(),
        }])?;
        assert!(py_eq(
            &m.sequence.key_to_value("meter", &t, None)?,
            &5.0.into()
        ));
        assert_eq!(m.keys_first_datetime(&["meter".into()])?["meter"].n.hour, 3);
        assert_eq!(m.sequence.db_keep_hours(), Some(48));
        assert_eq!(m.sequence.settings.autosave_interval_sec, Some(20));
        assert!(
            m.reconfigure(&Value::None, &[], SequenceSettings::default())
                .is_err()
        );
        assert!(py_eq(
            &m.sequence.key_to_value("presence", &t, None)?,
            &1.0.into()
        ));
        assert_eq!(m.sequence.db_save_records()?, usize::from(enabled));
    }
    store.close()?;
    let mut m = measurement(&DatabaseStore::new(env)?)?;
    m.reconfigure(&updated, &[], SequenceSettings::default())?;
    assert!(py_eq(
        &m.sequence.key_to_value("meter", &t, None)?,
        &5.0.into()
    ));
    assert!(py_eq(
        &m.sequence.key_to_value("presence", &t, None)?,
        &1.0.into()
    ));
    Ok(())
}

#[test]
fn sqlite_restarts_with_distinct_dst_samples_quality_and_ordered_stats() -> TestResult {
    let dir = Folder::new();
    let folder = dir.0.join("nested/folder");
    let cfg = model(
        database_common_settings(),
        r#"{"provider":"SQLite","keep_duration_h":42,"autosave_interval_sec":15}"#,
    );
    let fs = Fs::current()?;
    let a = datetime("2024-10-27T00:30:01.987654Z", "Europe/Berlin")?;
    let b = datetime("2024-10-27T01:30:01.123456Z", "Europe/Berlin")?;
    let end = datetime("2024-10-27T02:00:00Z", "UTC")?;
    let quality = SampleQuality {
        status: SampleStatus::Unavailable,
        generation: Some("meter-ä".into()),
        reset: true,
    };
    {
        let db = DatabaseStore::configured(&folder, &cfg)?;
        let mut m = measurement(&db)?;
        m.import_samples(&[
            MeasurementSample {
                date_time: b.clone(),
                key: "meter".into(),
                value: None,
                quality: quality.clone(),
            },
            MeasurementSample {
                date_time: a.clone(),
                key: "meter".into(),
                value: Some(3.125),
                quality: SampleQuality::default(),
            },
        ])?;
        assert!(m.save(&fs, None)?);
        assert_eq!(m.sequence.db_compact(None)?, 0);
        let mut p = provider(&db)?;
        p.update_value(&a, vec![("power_w".into(), 12.5.into())])?;
        assert_eq!(p.db_save_records()?, 1);
        db.close()?;
    }
    let file = folder.join("db/sqlitedatabase/data.db");
    assert!(file.is_file());
    let db = DatabaseStore::configured(&folder, &cfg)?;
    let mut m = measurement(&db)?;
    let Value::Dict(stats) = m.sequence.db_get_stats()? else {
        panic!("stats")
    };
    let keys: Vec<_> = stats
        .iter()
        .map(|(k, _)| k.as_str_like().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "enabled",
            "backend",
            "path",
            "memory_records",
            "compression_enabled",
            "keep_duration_h",
            "autosave_interval_sec",
            "total_records",
            "page_count",
            "page_size",
            "database_size",
            "file_path",
            "namespace",
            "namespace_count",
            "timestamp_range"
        ]
    );
    for (name, value) in [
        ("backend", Value::from("sqlite")),
        ("namespace", "Measurement".into()),
        ("file_path", file.to_string_lossy().as_ref().into()),
        (
            "path",
            file.parent().unwrap().to_string_lossy().as_ref().into(),
        ),
        ("memory_records", 0.into()),
        ("compression_enabled", true.into()),
        ("keep_duration_h", 42.into()),
        ("autosave_interval_sec", 15.into()),
        ("total_records", 2.into()),
        ("namespace_count", 2.into()),
    ] {
        assert!(py_eq(stats.get_str(name).unwrap(), &value), "{name}");
    }
    assert!(m.sequence.is_empty());
    assert!(m.load(&fs, None)?);
    let samples = m.get_samples("meter", &a, &end, 2)?;
    assert_eq!(samples.len(), 2);
    assert_eq!(instant_us(&samples[0].date_time)?, instant_us(&a)?);
    assert_eq!(instant_us(&samples[1].date_time)?, instant_us(&b)?);
    assert_eq!(samples[0].value, Some(3.125));
    assert_eq!(samples[1].value, None);
    assert_eq!(samples[1].quality, quality);
    let mut p = provider(&db)?;
    assert!(py_eq(&p.key_to_value("power_w", &a, None)?, &12.5.into()));
    assert_eq!(p.db_count_records()?, 1);
    Ok(())
}

/// `tests/data/former_storage.db` was written by Wattwerk on 2026-12-28: local times, in the
/// second 02:00 hour of the clock change as a `datetime` with its fold, half compressed.
#[test]
fn a_file_of_the_former_format_opens_and_keeps_its_data() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.keep_duration_h = None;
    let folder = env.data_folder_path.join("db/sqlitedatabase");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(
        folder.join("data.db"),
        include_bytes!("data/former_storage.db"),
    )?;
    let times = [
        "2024-10-26T23:30:00Z",
        "2024-10-27T00:30:01.987654Z",
        "2024-10-27T00:45:00Z",
        "2024-10-27T01:30:01.123456Z",
        "2024-10-27T01:45:00Z",
        "2024-10-27T02:30:00Z",
    ]
    .map(|iso| instant_us(&datetime(iso, "UTC").unwrap()).unwrap());
    let expected = [0.0, 1.0, 3.0, 2.0, 4.0, 5.0];
    let check = |seq: &mut DataSequence, key: &str| -> TestResult {
        let (series, errors) = errors(|| seq.key_to_raw_series(key, None, None, false));
        let series = series?;
        assert_eq!(errors, [""; 0]);
        assert_eq!(series.index, times);
        assert_eq!(series.values.as_floats(), expected);
        assert_eq!(seq.db_count_records()?, 6);
        Ok(())
    };
    let key = b"20241027T013001Z".to_vec();
    {
        let db = DatabaseStore::new(env.clone())?;
        let mut p = provider(&db)?;
        check(&mut p, "power_w")?;
        let mut m = measurement(&db)?;
        check(&mut m.sequence, "meter")?;
        let samples = m.get_samples(
            "meter",
            &datetime("2024-10-26T23:00Z", "UTC")?,
            &datetime("2024-10-27T03:00Z", "UTC")?,
            10,
        )?;
        assert_eq!(samples[3].quality.status, SampleStatus::Invalid);
        assert_eq!(samples[4].quality.status, SampleStatus::Measured);
        // Editing rewrites a record in the present form.
        for row in 0..6 {
            p.modify_at(row, |class, row| {
                class.set(row, "price_wh", Value::Float(0.5))
            })?;
        }
        assert_eq!(p.db_save_records()?, 6);
        // As Python EOS stored it: the local time without its fold, one hour early.
        let mut local = datetime("2024-10-27T01:30:01.123456Z", "Europe/Berlin")?;
        assert_eq!(local.fold, 1);
        local.fold = 0;
        let row = Pickled::dict(vec![
            (
                Pickled::str("date_time"),
                pickle::convert::datetime_value(&local)?,
            ),
            (
                Pickled::str("configured_data"),
                Pickled::dict(vec![(Pickled::str("meter"), Pickled::Float(2.0))]),
            ),
        ]);
        db.close()?;
        let mut disk = Database::new(env.clone());
        disk.save_records(
            &[(key.clone(), pickle::dumps(&row, pickle::HIGHEST_PROTOCOL)?)],
            Some("Measurement"),
        )?;
        disk.close()?;
    }
    let db = DatabaseStore::new(env.clone())?;
    check(&mut provider(&db)?, "power_w")?;
    check(&mut measurement(&db)?.sequence, "meter")?;
    assert_eq!(
        db.store("LoadImport")?
            .unwrap()
            .metadata("LoadImport", "last_compact_cutoff_900")?
            .as_deref(),
        Some("20241026T233000Z")
    );
    db.close()?;
    let mut disk = Database::new(env);
    let stored = disk.iterate_records(None, None, Some("LoadImport"), false)?;
    let Pickled::Dict(row) = pickle::loads(&disk.deserialize_data(&stored[3].1)?)? else {
        panic!("a record")
    };
    let date_time = pickle::convert::value_datetime(&row.items.borrow()[0].1)?;
    assert_eq!(stored[3].0, key);
    assert_eq!(date_time.timezone_name().as_deref(), Some("UTC"));
    Ok(())
}

#[test]
fn vacuum_and_compaction_count_from_now_at_most() -> TestResult {
    use eos_time::context::{Clock, Context, Environ, with_context};
    use eos_time::tzdb::TzSource;
    // A forecast reaches ahead of the clock, and one meter has a wrong clock.
    let now = 1_735_740_000_000_000; // 2025-01-01T14:00:00Z
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
    with_context(context, || {
        let dir = Folder::new();
        let mut env = dir.env("SQLite");
        env.database.keep_duration_h = Some(5);
        let db = DatabaseStore::new(env)?;
        let time = |h: i64| DbTimestamp(now / 1_000_000 + h * 3600);
        let mut p = provider(&db)?;
        for h in (-10..=48).chain([87_600]) {
            p.update_value(
                &time(h).to_datetime()?,
                vec![("power_w".into(), (h as f64).into())],
            )?;
        }
        p.save()?;
        let mut p = provider(&db)?;
        let tiers = [(
            common::duration(&"2 hours".into())?,
            common::duration(&"2 hours".into())?,
        )];
        // Only the ten hours until two hours ago are old: 04:00 to 12:00.
        assert_eq!(p.db_compact(Some(&tiers))?, 8);
        let (_, kept) = p.key_to_lists("power_w", Some(&time(-2).to_datetime()?), None, true)?;
        assert_eq!(kept.len(), 52);
        assert!(py_eq(&kept[3], &1.0.into()));
        // The record at the cutoff stays; the later of two limits holds.
        assert_eq!(p.db_vacuum(None, None)?, 3);
        assert_eq!(p.db_timestamp_range()?.0, Some(time(-4)));
        assert_eq!(p.db_vacuum(Some(3), Some(Bound::At(time(-8))))?, 1);
        assert_eq!(p.db_vacuum(Some(3), Some(Bound::At(time(-1))))?, 1);
        assert_eq!(p.db_timestamp_range()?.0, Some(time(-1)));
        assert_eq!(p.db_vacuum(Some(0), Some(Bound::At(time(5))))?, 51);
        Ok(())
    })
}

#[test]
fn persisted_windows_metadata_vacuum_and_deletions() -> TestResult {
    let dir = Folder::new();
    let times = (0..6)
        .map(|h| datetime(&format!("2025-01-01T0{h}:00Z"), "UTC"))
        .collect::<Result<Vec<_>, _>>()?;
    {
        let env = dir.env("SQLite");
        let db = DatabaseStore::new(env.clone())?;
        let mut p = provider(&db)?;
        for i in [3, 0, 4, 1, 2, 5] {
            p.update_value(&times[i], vec![("power_w".into(), Value::from(i as i64))])?;
        }
        p.update_value(&times[1], vec![("label".into(), "still here".into())])?;
        assert_eq!(p.db_save_records()?, 6);
        let mut handle = db.store("LoadImport")?.unwrap();
        handle.set_metadata("LoadImport", "last_compact_cutoff_900", "20250101T030000Z")?;
        handle.set_metadata("LoadImport", "last_compact_cutoff_3600", "20250101T000000Z")?;
        db.close()?;
        let mut disk = Database::new(env.clone());
        let meta = disk.get_metadata(Some("LoadImport"))?.unwrap();
        let Pickled::Dict(fields) = pickle::loads(&meta)? else {
            panic!("metadata")
        };
        let fields = fields.items.borrow();
        assert_eq!(fields.len(), 7);
        assert!(matches!(fields[0].1, Pickled::Int(pickle::PyInt::Small(1))));
        assert_eq!(fields[2].1.as_str(), Some("LoadImport"));
        assert!(matches!(fields[3].1, Pickled::Bool(true)));
        assert_eq!(fields[4].1.as_str(), Some("Database"));
        disk.close()?;
        let db = DatabaseStore::new(env.clone())?;
        let mut p = provider(&db)?;
        assert_eq!(p.db_count_records()?, 6);
        assert!(p.is_empty());
        assert!(py_eq(
            &p.key_to_value("label", &times[1], None)?,
            &"still here".into()
        ));
        assert_eq!(p.len(), 1);
        assert_eq!(
            p.db_next_timestamp(DbTimestamp::from_datetime(&times[1])?)?,
            Some(DbTimestamp::from_datetime(&times[2])?)
        );
        assert!(py_eq(
            &Value::List(
                p.key_to_lists("power_w", Some(&times[2]), Some(&times[4]), false)?
                    .1
            ),
            &Value::List(vec![2.0.into(), 3.0.into()])
        ));
        assert_eq!(p.len(), 3);
        assert_eq!(p.delete_by_datetime(Some(&times[2]), Some(&times[3]))?, 1);
        assert_eq!(p.db_count_records()?, 5);
        assert_eq!(p.records()?.len(), 5);
        assert_eq!(p.db_save_records()?, 1);
        assert_eq!(p.db_vacuum(None, None)?, 2);
        assert_eq!(p.db_count_records()?, 3);
        db.close()?;
        let db = DatabaseStore::new(env)?;
        assert_eq!(
            db.store("LoadImport")?
                .unwrap()
                .metadata("LoadImport", "last_compact_cutoff_900")?
                .as_deref(),
            Some("20250101T030000Z")
        );
        let mut p = provider(&db)?;
        assert!(p.load()?);
        assert!(py_eq(
            &Value::List(p.key_to_lists("power_w", None, None, false)?.1),
            &Value::List(vec![3.0.into(), 4.0.into(), 5.0.into()])
        ));
        assert_eq!(p.db_vacuum(Some(0), None)?, 3);
        db.close()?;
    }
    Ok(())
}

#[test]
fn disabled_and_bad_storage_return_explicit_results() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("NoDB");
    for id in [Some("NoDB".into()), None] {
        env.database.provider = id;
        assert!(
            DatabaseStore::new(env.clone())?
                .store("Measurement")?
                .is_none()
        );
        assert!(!env.data_folder_path.exists());
    }
    assert!(DatabaseStore::new(dir.env("unknown")).is_err());
    let env = dir.env("SQLite");
    std::fs::write(&env.data_folder_path, b"file")?;
    assert!(DatabaseStore::new(env.clone()).is_err());
    std::fs::remove_file(&env.data_folder_path)?;
    let mut disk = Database::new(env.clone());
    disk.save_records(
        &[(b"20250701T000000Z".to_vec(), b"broken".to_vec())],
        Some("LoadImport"),
    )?;
    disk.close()?;
    let db = DatabaseStore::new(env)?;
    let mut p = provider(&db)?;
    let dt = datetime("2025-02-01T00:00Z", "UTC")?;
    p.update_value(&dt, vec![("power_w".into(), 11.0.into())])?;
    assert!(p.save()?);
    assert_eq!(p.db_count_records()?, 2);
    p.load()?;
    assert_eq!(p.len(), 1);
    assert!(py_eq(&p.key_to_value("power_w", &dt, None)?, &11.0.into()));
    assert_eq!(
        db.store("LoadImport")?
            .unwrap()
            .count_records("LoadImport", Bound::End, Bound::End)?,
        0
    );
    Ok(())
}

fn sqlite_connection(
    dir: &Folder,
) -> Result<eos_database::sqlite3::Connection, Box<dyn std::error::Error>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(eos_database::sqlite3::Connection::connect(
        dir.env("SQLite")
            .data_folder_path
            .join("db/sqlitedatabase/data.db")
            .as_os_str()
            .as_bytes(),
    )?)
}

#[test]
fn failed_sqlite_transactions_leave_writes_and_tombstones_retryable() -> TestResult {
    let dir = Folder::new();
    let db = DatabaseStore::new(dir.env("SQLite"))?;
    let mut p = provider(&db)?;
    let mut conn = sqlite_connection(&dir)?;
    let dt = datetime("2026-03-04T11:00Z", "UTC")?;
    p.update_value(&dt, vec![("power_w".into(), 4.0.into())])?;
    conn.execute("CREATE TRIGGER reject_insert BEFORE INSERT ON records BEGIN SELECT RAISE(ABORT, 'insert failed'); END", &[])?;
    assert_eq!(p.save().unwrap_err().message, "insert failed");
    conn.execute("DROP TRIGGER reject_insert", &[])?;
    assert_eq!(p.db_save_records()?, 1);
    assert_eq!(p.delete_by_datetime(None, None)?, 1);
    conn.execute("CREATE TRIGGER reject_delete BEFORE DELETE ON records BEGIN SELECT RAISE(ABORT, 'delete failed'); END", &[])?;
    assert_eq!(p.save().unwrap_err().message, "delete failed");
    assert!(!p.load()?);
    conn.execute("DROP TRIGGER reject_delete", &[])?;
    assert_eq!(p.db_save_records()?, 1);
    assert_eq!(provider(&db)?.db_count_records()?, 0);
    Ok(())
}

#[test]
fn failed_later_batches_resume_without_double_counting() -> TestResult {
    let dir = Folder::new();
    let db = DatabaseStore::new(dir.env("SQLite"))?;
    let mut conn = sqlite_connection(&dir)?;
    let mut p = provider(&db)?;
    let times = (0..6)
        .map(|h| datetime(&format!("2025-01-01T0{h}:00Z"), "UTC"))
        .collect::<Result<Vec<_>, _>>()?;
    for i in [3, 0, 4, 1, 2] {
        p.update_value(&times[i], vec![("power_w".into(), Value::Float(i as f64))])?;
    }
    // Fail on row four, rolling back row three in the same transaction.
    conn.execute(
        "CREATE TRIGGER reject_insert BEFORE INSERT ON records
         WHEN CAST(NEW.key AS TEXT) = '20250101T030000Z'
         BEGIN SELECT RAISE(ABORT, 'insert failed'); END",
        &[],
    )?;
    assert_eq!(p.db_save_records().unwrap_err().message, "insert failed");
    assert_eq!(provider(&db)?.db_count_records()?, 2);
    assert_eq!(p.db_count_records()?, 5);
    conn.execute("DROP TRIGGER reject_insert", &[])?;
    assert_eq!(p.db_save_records()?, 3);
    assert_eq!(provider(&db)?.db_count_records()?, 5);
    assert_eq!(p.delete_by_datetime(Some(&times[0]), Some(&times[5]))?, 5);
    conn.execute(
        "CREATE TRIGGER reject_delete BEFORE DELETE ON records
         WHEN CAST(OLD.key AS TEXT) = '20250101T030000Z'
         BEGIN SELECT RAISE(ABORT, 'delete failed'); END",
        &[],
    )?;
    assert_eq!(p.db_save_records().unwrap_err().message, "delete failed");
    assert_eq!(provider(&db)?.db_count_records()?, 3);
    assert_eq!(p.db_count_records()?, 0);
    // Reinsert one committed delete and one still pending delete.
    for i in [0, 3] {
        p.update_value(&times[i], vec![("power_w".into(), 9.0.into())])?;
    }
    assert_eq!(p.db_count_records()?, 2);
    conn.execute("DROP TRIGGER reject_delete", &[])?;
    assert_eq!(p.db_save_records()?, 4);
    assert_eq!(p.db_save_records()?, 0);
    let mut cold = provider(&db)?;
    assert_eq!(cold.db_count_records()?, 2);
    for i in [0, 3] {
        assert!(py_eq(
            &cold.key_to_value("power_w", &times[i], None)?,
            &9.0.into()
        ));
    }
    Ok(())
}

#[test]
fn changing_compression_preserves_records() -> TestResult {
    let dir = Folder::new();
    let env = dir.env("SQLite");
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    let a = datetime("2026-01-01T04:30Z", "UTC")?;
    let b = datetime("2026-01-01T05:30Z", "UTC")?;
    p.update_value(&a, vec![("power_w".into(), 20.25.into())])?;
    assert!(p.save()?);
    let cfg = model(
        database_common_settings(),
        r#"{"provider":"SQLite","compression_level":0,"initial_load_window_h":4}"#,
    );
    db.reconfigure(&cfg)?;
    let disabled = model(
        database_common_settings(),
        r#"{"provider":"NoDB","compression_level":0,"keep_duration_h":12}"#,
    );
    db.reconfigure(&disabled)?;
    assert_eq!(db.sequence_settings(None).keep_duration_h, Some(12));
    assert!(db.store("LoadImport")?.is_some());
    p.update_value(&b, vec![("power_w".into(), 21.75.into())])?;
    assert_eq!(p.db_save_records()?, 1);
    let mut old = provider(&db)?;
    assert!(old.get_nearest_by_datetime(&a, None)?.is_some());
    assert_eq!(old.len(), 1);
    db.close()?;
    let mut disk = Database::new(env);
    let raw = disk.iterate_records(None, None, Some("LoadImport"), false)?;
    assert!(raw[0].1.starts_with(b"\x1f\x8b"));
    assert!(raw[1].1.starts_with(b"\x80\x05"));
    assert!(old.get_by_datetime(&b, None)?.is_some());
    Ok(())
}

#[test]
fn sqlite_compaction_persists_cutoffs_and_skips_already_compacted_windows() -> TestResult {
    let dir = Folder::new();
    let env = dir.env("SQLite");
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    for (time, value) in [("00:02", 1.25), ("00:07", 2.5), ("05:01", 8.0)] {
        let dt = datetime(&format!("2025-01-01T{time}Z"), "UTC")?;
        p.update_value(&dt, vec![("power_w".into(), value.into())])?;
    }
    assert!(p.save()?);
    let mut cold = provider(&db)?;
    assert_eq!(cold.db_compact(None)?, 2);
    db.close()?;
    let db = DatabaseStore::new(env)?;
    let mut cold = provider(&db)?;
    assert_eq!(cold.db_compact(None)?, 0);
    assert!(cold.is_empty());
    assert_eq!(cold.db_count_records()?, 2);
    let snapped = datetime("2025-01-01T00:00Z", "UTC")?;
    assert!(py_eq(
        &cold.key_to_value("power_w", &snapped, None)?,
        &1.25.into()
    ));
    assert_eq!(
        db.store("LoadImport")?
            .unwrap()
            .metadata("LoadImport", "last_compact_cutoff_900")?
            .as_deref(),
        Some("20250101T030000Z")
    );
    Ok(())
}

#[test]
fn unreadable_records_are_skipped_and_stay_in_the_database() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.batch_size = 1;
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    let t = datetime("2025-01-01T00:00Z", "UTC")?;
    p.update_value(&t, vec![("power_w".into(), 2.0.into())])?;
    assert!(p.save()?);
    let mut disk = Database::new(env);
    let (_, raw) = disk
        .iterate_records(None, None, Some("LoadImport"), false)?
        .remove(0);
    // The key of a record is right where its date-time differs.
    let damaged = datetime("2025-07-01T00:00Z", "UTC")?;
    let key = b"20250701T000000Z".to_vec();
    disk.save_records(&[(key.clone(), raw)], Some("LoadImport"))?;
    let mut cold = provider(&db)?;
    let row = cold.get_by_datetime(&damaged, None)?.expect("a record");
    assert_eq!(instant_us(row.date_time().unwrap())?, instant_us(&damaged)?);
    let oversized = vec![b'x'; eos_database::backend::MAX_RECORD_BYTES + 1];
    for bad in [
        b"\x80\x05]\x94h\x00a.".to_vec(),
        b"\x1f\x8b".to_vec(),
        oversized,
    ] {
        disk.save_records(&[(key.clone(), bad.clone())], Some("LoadImport"))?;
        let mut cold = provider(&db)?;
        let (found, reports) = errors(|| -> eos_data::Result<_> {
            Ok((
                cold.load()?,
                cold.get_by_datetime(&damaged, None)?.is_some(),
            ))
        });
        assert_eq!(found?, (false, false));
        let [report] = &reports[..] else {
            panic!("one report: {reports:?}")
        };
        assert!(
            report.starts_with(
                "Skipped 1 unreadable records of database 'LoadImport', they stay in the \
                 database: b'20250701T000000Z' ("
            ),
            "{report}"
        );
        let later = datetime("2026-01-01T00:00Z", "UTC")?;
        cold.update_value(&later, vec![("power_w".into(), 5.0.into())])?;
        let (_, values) = cold.key_to_lists("power_w", None, None, true)?;
        assert!(py_eq(
            &Value::List(values),
            &Value::List(vec![2.0.into(), 5.0.into()])
        ));
        assert_eq!(cold.records()?.len(), 2);
        // Neither a deletion nor a vacuum nor a compaction removes it.
        assert_eq!(cold.delete_by_datetime(Some(&damaged), None)?, 1);
        cold.save()?;
        cold.db_compact(None)?;
        assert_eq!(cold.db_vacuum(Some(0), None)?, 1);
        let left = disk.iterate_records(None, None, Some("LoadImport"), false)?;
        assert_eq!(left, [(key.clone(), bad)]);
        cold.update_value(&t, vec![("power_w".into(), 2.0.into())])?;
        cold.save()?;
    }
    disk.set_metadata(Some(b"broken"), Some("LoadImport"))?;
    assert!(db.store("LoadImport").is_err());
    Ok(())
}

#[test]
fn scoped_meter_budget_counts_only_requested_channels_and_their_context() -> TestResult {
    use eos_time::{duration::Duration, timedelta::Num};

    let dir = Folder::new();
    let db = DatabaseStore::new(dir.env("SQLite"))?;
    let settings = model(
        measurement_settings(),
        r#"{"pv_production_emr_keys":["east","west"],"load_emr_keys":["load"]}"#,
    );
    let open = || -> eos_data::Result<Measurement> {
        let mut m = Measurement::new(&settings, &[])?;
        m.sequence = m.sequence.with_store(db.store("Measurement")?.unwrap());
        Ok(m)
    };
    let mut writer = open()?;
    for (date, key, value) in [
        ("2015-01-01T00:00Z", "east", 0.0),
        ("2025-01-01T00:30Z", "west", 4.0),
        ("2025-01-01T01:00Z", "east", 1.0),
        ("2025-01-01T01:15Z", "load", 100.0),
        ("2025-01-01T02:00Z", "east", 3.0),
        ("2025-01-01T02:00Z", "west", 7.0),
        ("2025-01-10T02:00Z", "west", 12.0),
    ] {
        writer
            .sequence
            .update_value(&datetime(date, "UTC")?, vec![(key.into(), value.into())])?;
    }
    writer.sequence.save()?;
    let mut m = open()?;
    m.import_samples(&[MeasurementSample {
        date_time: datetime("2025-01-01T01:30Z", "UTC")?,
        key: "east".into(),
        value: Some(2.0),
        quality: SampleQuality {
            status: SampleStatus::Invalid,
            ..Default::default()
        },
    }])?;
    let keys = ["west".into(), "east".into(), "west".into()];
    let start = datetime("2025-01-01T01:00Z", "UTC")?;
    let end = datetime("2025-01-01T02:00Z", "UTC")?;
    let (a, b) = (instant_us(&start)?, instant_us(&end)?);
    let period = m.meter_period_in(&keys, "test", a..b)?.unwrap();
    assert_eq!(
        (instant_us(&period.first)?, instant_us(&period.last)?),
        (a, b)
    );
    assert_eq!(m.meter_instants(&keys, a, b, 2)?, [vec![], vec![a]]);
    assert_eq!(
        m.meter_instants(&keys, a, b, 1).unwrap_err().class,
        "NotSupported"
    );
    let hour = Duration::from_seconds(Num::Int(3600))?;
    let values = m.meter_energy_kwh_limited(&keys, &start, &end, &hour, 5)?;
    assert_eq!(values.len(), 2);
    // West interpolates from the predecessor. The pending invalid east
    // reading breaks continuity even though resolution selection skips it.
    assert_eq!(values[0].1, [2.0]);
    assert!(values[1].1[0].is_nan());
    assert_eq!(
        m.meter_energy_kwh_limited(&keys, &start, &end, &hour, 4)
            .unwrap_err()
            .class,
        "NotSupported"
    );
    assert_eq!(m.sequence.len(), 5);
    Ok(())
}

#[test]
fn first_and_last_measurements_skip_unrelated_history() -> TestResult {
    let dir = Folder::new();
    let db = DatabaseStore::new(dir.env("SQLite"))?;
    let mut m = measurement(&db)?;
    let dates = [
        "2025-01-01T04:30Z",
        "2025-01-15T05:30Z",
        "2025-04-04T06:30Z",
    ]
    .map(|s| datetime(s, "UTC").unwrap());
    for dt in &dates {
        m.sequence
            .update_value(dt, vec![("meter".into(), 5.0.into())])?;
    }
    assert!(m.sequence.save()?);
    let mut m = measurement(&db)?;
    let keys = ["meter".into()];
    assert_eq!(
        instant_us(&m.keys_first_datetime(&keys)?["meter"])?,
        instant_us(&dates[0])?
    );
    assert_eq!(m.sequence.len(), 1);
    assert_eq!(
        instant_us(&m.keys_last_datetime(&keys)?["meter"])?,
        instant_us(&dates[2])?
    );
    assert_eq!(m.sequence.len(), 2);
    assert_eq!(m.sequence.db_count_records()?, 3);
    Ok(())
}

#[test]
#[ignore = "on-disk stress test, run separately with --ignored and TMPDIR under /var/tmp"]
fn long_measurement_history_stays_bounded_across_restart_and_eviction() -> TestResult {
    use eos_pydantic::value::Dict;
    use eos_pydantic_time::objects::from_datetime;

    const COUNT: usize = 250_001;
    let dir = Folder::new();
    let env = || {
        let mut env = dir.env("SQLite");
        env.database.keep_duration_h = None;
        env.database.batch_size = 100;
        env.database.compression_level = 0;
        env
    };
    let start = DbTimestamp::from_datetime(&datetime("2023-01-01T00:00Z", "UTC")?)?;
    let time = |i: usize| DbTimestamp(start.0 + i as i64 * 300);
    // The raw values alone exceed the former 256 MiB save limit. Seed in
    // chunks so even the old writer can build the database for the regression.
    let tag = "meter-".repeat(180);
    {
        let db = DatabaseStore::new(env())?;
        let mut store = db.store("Measurement")?.unwrap();
        let mut rows = Vec::new();
        for i in 0..COUNT {
            let ts = time(i);
            let values = Dict::from_str_pairs(vec![
                ("meter".into(), Value::Float(i as f64)),
                ("tag".into(), Value::Str(tag.clone())),
            ]);
            rows.push((
                ts,
                Value::Dict(Dict::from_str_pairs(vec![
                    ("date_time".into(), from_datetime(ts.to_datetime()?)),
                    ("configured_data".into(), Value::Dict(values)),
                    ("sample_quality".into(), Value::Dict(Dict::new())),
                ])),
            ));
            if rows.len() == 1000 || i + 1 == COUNT {
                assert_eq!(
                    store.save_records("Measurement", std::mem::take(&mut rows))?,
                    (i % 1000) + 1
                );
            }
        }
        db.close()?;
    }
    let db = DatabaseStore::new(env())?;
    let mut m = measurement(&db)?;
    assert!(m.load(&Fs::current()?, None)?);
    assert_eq!(m.sequence.len(), 48 * 12);
    assert_eq!(m.sequence.db_count_records()?, COUNT);
    let mean = m.sequence.key_to_series("meter", &SeriesQuery::default())?;
    assert_eq!(mean.index.len(), COUNT.div_ceil(12));
    assert_eq!(mean.values.as_floats()[0], 5.5);
    assert_eq!(mean.values.as_floats().last(), Some(&249_998.0));
    assert!(m.sequence.len() <= CACHE_ROWS);
    let total = m.load_total_kwh(None, None, None)?;
    assert_eq!(total.len(), COUNT.div_ceil(12));
    assert!(total[..total.len() - 1].iter().all(|v| *v == 12.0));
    assert!(total.last().unwrap().is_nan());
    assert!(m.sequence.len() <= CACHE_ROWS);
    let at = time(100_000).to_datetime()?;
    m.sequence
        .update_value(&at, vec![("meter".into(), (-1.0).into())])?;
    let deleted = time(199_999).to_datetime()?;
    assert_eq!(
        m.sequence
            .delete_by_datetime(Some(&deleted), Some(&time(200_000).to_datetime()?))?,
        1
    );
    let mut seen = 0;
    for start in (0..COUNT).step_by(8000) {
        m.sequence.visit_records(
            Bound::At(time(start)),
            Bound::At(time(start + 8000)),
            |row| {
                if seen == 199_999 {
                    seen += 1;
                }
                assert_eq!(
                    DbTimestamp::from_datetime(row.date_time().unwrap())?,
                    time(seen)
                );
                let expected = if seen == 100_000 { -1.0 } else { seen as f64 };
                assert!(py_eq(
                    row.configured_value("meter").unwrap(),
                    &expected.into()
                ));
                assert_eq!(
                    row.configured_value("tag").and_then(Value::as_str_like),
                    Some(tag.as_str())
                );
                seen += 1;
                Ok(())
            },
        )?;
        assert!(m.sequence.len() <= CACHE_ROWS + 1);
    }
    assert_eq!(seen, COUNT);
    assert_eq!(m.sequence.db_save_records()?, 2);
    db.close()?;
    let db = DatabaseStore::new(env())?;
    let mut m = measurement(&db)?;
    assert!(py_eq(
        &m.sequence.key_to_value("meter", &at, None)?,
        &(-1.0).into()
    ));
    assert!(m.sequence.get_by_datetime(&deleted, None)?.is_none());
    assert_eq!(m.sequence.db_vacuum(Some(1), None)?, COUNT - 1 - 13);
    assert_eq!(measurement(&db)?.sequence.db_count_records()?, 13);
    Ok(())
}

#[test]
fn old_corruption_does_not_disturb_startup_queries_and_vacuum() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.initial_load_window_h = Some(2);
    let mut raw = Database::new(env.clone());
    for name in ["LoadImport", "Measurement"] {
        raw.save_records(
            &[(b"20240201T010000Z".to_vec(), b"broken".to_vec())],
            Some(name),
        )?;
    }
    raw.close()?;
    let db = DatabaseStore::new(env)?;
    let t = datetime("2026-03-04T11:00Z", "UTC")?;
    let mut writer = measurement(&db)?;
    writer
        .sequence
        .update_value(&t, vec![("meter".into(), 15.0.into())])?;
    writer.sequence.save()?;
    let mut forecast = provider(&db)?;
    forecast.update_value(&t, vec![("power_w".into(), 15.0.into())])?;
    forecast.save()?;
    for (mut seq, key) in [
        (measurement(&db)?.sequence, "meter"),
        (provider(&db)?, "power_w"),
    ] {
        let (loaded, reports) = errors(|| seq.load());
        assert!(loaded?);
        assert_eq!(reports, [""; 0]);
        assert_eq!(seq.len(), 1);
        assert_eq!(seq.db_count_records()?, 2);
        for expected in [1, 0] {
            let (lists, reports) = errors(|| seq.key_to_lists(key, None, None, true));
            assert_eq!(lists?.1.len(), 1);
            assert_eq!(reports.len(), expected, "{reports:?}");
        }
        assert_eq!(seq.collect_records()?.len(), 1);
        assert!(py_eq(&seq.key_to_value(key, &t, None)?, &15.0.into()));
        assert_eq!(seq.db_vacuum(Some(1), None)?, 0);
        assert_eq!(seq.records()?.len(), 1);
    }
    Ok(())
}

#[test]
fn disabled_warming_does_not_hide_history_or_trigger_file_fallback() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.initial_load_window_h = Some(0);
    let fs = Fs::new(dir.0.clone());
    let folder = fs.cwd();
    let path = dir.0.join("measurement.json");
    let t = datetime("2025-03-01T04:30Z", "UTC")?;
    let mut memory = Measurement::new(&meter(), &[])?;
    memory
        .sequence
        .update_value(&t, vec![("meter".into(), 99.0.into())])?;
    std::fs::create_dir(&path)?;
    assert!(memory.save(&fs, Some(&folder)).is_err());
    assert_eq!(memory.sequence.pending_writes(), 1);
    std::fs::remove_dir(&path)?;
    assert!(memory.save(&fs, Some(&folder))?);
    assert_eq!(memory.sequence.pending_writes(), 0);
    let file = std::fs::read(&path)?;
    let db = DatabaseStore::new(env)?;
    let mut first = measurement(&db)?;
    assert!(!first.load(&fs, Some(&folder))?);
    assert_eq!(first.sequence.db_count_records()?, 0);
    first
        .sequence
        .update_value(&t, vec![("meter".into(), 12.0.into())])?;
    assert!(first.save(&fs, Some(&folder))?);
    // Nothing to write is no failure, and writes no file beside the database.
    assert!(first.save(&fs, Some(&folder))?);
    assert_eq!(std::fs::read(&path)?, file);
    let mut cold = measurement(&db)?;
    assert!(!cold.load(&fs, Some(&folder))?);
    assert!(cold.sequence.is_empty());
    assert_eq!(cold.load_total_kwh(None, None, None)?.len(), 1);
    assert!(py_eq(
        &cold.sequence.key_to_value("meter", &t, None)?,
        &12.0.into()
    ));
    let mut restored = Measurement::new(&meter(), &[])?;
    assert!(restored.load(&fs, Some(&folder))?);
    assert!(py_eq(
        &restored.sequence.key_to_value("meter", &t, None)?,
        &99.0.into()
    ));
    Ok(())
}

/// A save on another thread adds only the changes, and leaves the same file or rows as the
/// owner's own save.
#[test]
fn unsaved_changes_are_added_to_what_is_saved() -> TestResult {
    let dir = Folder::new();
    let fs = Fs::new(dir.0.clone());
    let folder = fs.cwd();
    let path = dir.0.join("measurement.json");
    let at = |hour: u8| datetime(&format!("2025-03-01T{hour:02}:30Z"), "UTC");
    let set = |m: &mut Measurement, hour, value: f64| {
        let values = vec![("meter".into(), value.into())];
        m.sequence.update_value(&at(hour).unwrap(), values)
    };
    for database in [false, true] {
        let db = DatabaseStore::new(dir.env("SQLite"))?;
        let mut m = if database {
            measurement(&db)?
        } else {
            Measurement::new(&meter(), &[])?
        };
        for hour in 1..=4 {
            set(&mut m, hour, hour.into())?;
        }
        assert!(m.save(&fs, Some(&folder))?);
        assert!(m.unsaved(&fs, Some(&folder), None)?.is_none());
        set(&mut m, 2, 20.0)?;
        set(&mut m, 0, 10.0)?;
        assert_eq!(
            m.sequence
                .delete_by_datetime(Some(&at(3)?), Some(&at(4)?))?,
            1
        );
        let write = |m: &mut Measurement, former| {
            let unsaved = m.unsaved(&fs, Some(&folder), former).unwrap().unwrap();
            let result = std::thread::scope(|s| s.spawn(|| unsaved.write()).join().unwrap());
            (unsaved, result)
        };
        let (first, result) = write(&mut m, None);
        result?;
        let (first, result) = write(&mut m, Some(first));
        result?;
        // A change after it is not saved yet.
        set(&mut m, 5, 50.0)?;
        m.saved(&first);
        assert!(!m.is_saved());
        let (second, result) = write(&mut m, Some(first));
        result?;
        m.saved(&second);
        assert!(m.is_saved());
        assert_eq!(m.sequence.pending_writes(), 0);
        let mut cold = if database {
            measurement(&db)?
        } else {
            let file = std::fs::read(&path)?;
            assert!(m.save(&fs, Some(&folder))?);
            assert_eq!(std::fs::read(&path)?, file);
            let mut cold = Measurement::new(&meter(), &[])?;
            assert!(cold.load(&fs, Some(&folder))?);
            // Without the saved records there is nothing to add to.
            set(&mut m, 6, 60.0)?;
            std::fs::remove_file(&path)?;
            assert!(write(&mut m, None).1.is_err());
            assert!(!path.exists());
            cold
        };
        let values = cold.sequence.key_to_lists("meter", None, None, true)?.1;
        let expected = [10.0, 1.0, 20.0, 4.0, 50.0].map(Value::from);
        assert_eq!(values.len(), expected.len());
        assert!(values.iter().zip(&expected).all(|(a, b)| py_eq(a, b)));
    }
    Ok(())
}

/// The conversion in batches gives the same energy as the one of the whole window, also
/// where source intervals overlap at the end of a batch.
#[test]
fn overlapping_readings_are_left_out_across_batches() -> TestResult {
    for reference in ["start", "end"] {
        let channel = format!(
            r#"{{"channels":{{"ev":{{"quantity":"interval_energy","unit":"Wh","interval_seconds":60,"timestamp_reference":"{reference}"}}}}}}"#
        );
        let mut m = Measurement::new(&model(measurement_settings(), &channel), &[])?;
        let start = datetime("2025-03-29T20:00Z", "UTC")?;
        let at = |s: i64| datetime_utc(instant_us(&start).unwrap_or(0) + s * 1_000_000);
        // Every 97th reading is late. The one after the first batch of 4096 is early.
        for i in 0..9000_i64 {
            let shift = match i {
                4096 => -10,
                _ if i % 97 == 0 => 20,
                _ => 0,
            };
            m.sequence.update_value(
                &at(i * 60 + shift)?,
                vec![("ev".into(), (100.0 + i as f64 / 7.0).into())],
            )?;
        }
        let end = at(9010 * 60)?;
        let step = eos_time::duration::Duration::from_seconds(eos_time::timedelta::Num::Int(180))?;
        let batches = m.meter_energy_kwh(&["ev".into()], &start, &end, &step)?;
        let whole: Vec<f64> = m
            .energy_intervals("ev", &start, &end, 180)?
            .iter()
            .map(|slot| slot.energy_wh.map_or(f64::NAN, |wh| wh / 1000.0))
            .collect();
        assert!(whole.iter().filter(|v| v.is_nan()).count() > 90);
        assert!(whole.iter().filter(|v| !v.is_nan()).count() > 2000);
        let bits = |values: &[f64]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&batches[0].1), bits(&whole), "{reference}");
    }
    Ok(())
}

#[test]
fn historical_edits_shadow_disk_in_both_directions_and_survive_eviction() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.initial_load_window_h = Some(1);
    env.database.compression_level = 0;
    env.database.batch_size = 100;
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    let time = |i: i64| DbTimestamp(1_750_000_000 + i * 3600);
    let dt = |i| time(i).to_datetime();
    let count = CACHE_ROWS as i64 + 200;
    for i in (0..count).rev() {
        p.update_value(
            &dt(i)?,
            vec![
                ("power_w".into(), (i as f64).into()),
                ("label".into(), "kept".into()),
            ],
        )?;
    }
    assert_eq!(p.len(), count as usize);
    assert_eq!(p.db_save_records()?, count as usize);
    assert!(p.len() <= CACHE_ROWS);
    let mut p = provider(&db)?;
    assert!(p.load()?);
    assert_eq!(p.len(), 1);
    assert!(p.records().is_err());
    assert_eq!(p.len(), 1);
    assert_eq!(p.delete_by_datetime(None, Some(&dt(2)?))?, 2);
    assert_eq!(p.delete_by_datetime(Some(&dt(count - 1)?), None)?, 1);
    assert_eq!(
        p.db_timestamp_range()?,
        (Some(time(2)), Some(time(count - 2)))
    );
    p.update_value(&dt(3)?, vec![("power_w".into(), (-1.0).into())])?;
    let inserted = DbTimestamp(time(2).0 + 1800);
    p.update_value(
        &inserted.to_datetime()?,
        vec![("power_w".into(), 2.5.into())],
    )?;
    p.key_delete_by_datetime("power_w", Some(&dt(4)?), Some(&dt(6)?))?;
    assert_eq!(p.db_next_timestamp(time(2))?, Some(inserted));
    assert_eq!(p.db_previous_timestamp(time(3))?, Some(inserted));
    assert_eq!(p.db_count_records()?, (count - 2) as usize);
    let rows = p.collect_records()?;
    assert_eq!(rows.len(), (count - 2) as usize);
    let class = p.record_class().clone();
    assert!(py_eq(&class.get(&rows[2], "power_w")?, &(-1.0).into()));
    assert!(py_eq(&class.get(&rows[3], "power_w")?, &Value::None));
    assert!(py_eq(&class.get(&rows[3], "label")?, &"kept".into()));
    assert!(p.len() <= CACHE_ROWS + 4);
    let (dates, values) = p.key_to_lists("power_w", None, None, true)?;
    assert_eq!(dates.len(), (count - 4) as usize);
    assert!(py_eq(&values[1], &2.5.into()));
    assert!(py_eq(&values[2], &(-1.0).into()));
    assert!(py_eq(&values[3], &6.0.into()));
    assert_eq!(p.key_to_dict("label", None, Some(&dt(7)?), true)?.len(), 5);
    assert_eq!(
        p.key_to_raw_series("power_w", Some(&dt(4)?), None, false)?
            .index
            .len(),
        (count - 5) as usize
    );
    let width = common::duration(&"6 hours".into())?;
    assert!(py_eq(
        &p.key_to_value("power_w", &dt(5)?, Some(&width))?,
        &6.0.into()
    ));
    assert_eq!(p.db_save_records()?, 7);
    db.close()?;
    let db = DatabaseStore::new(env)?;
    let mut cold = provider(&db)?;
    assert_eq!(cold.db_count_records()?, (count - 2) as usize);
    assert!(cold.get_by_datetime(&dt(0)?, None)?.is_none());
    assert!(py_eq(
        &cold.key_to_value("power_w", &dt(3)?, None)?,
        &(-1.0).into()
    ));
    assert!(py_eq(
        &cold.key_to_value("label", &dt(4)?, None)?,
        &"kept".into()
    ));
    assert!(py_eq(
        &cold.key_to_value("power_w", &dt(4)?, None)?,
        &Value::None
    ));
    Ok(())
}

#[test]
fn failed_vacuum_drops_only_committed_prefix_and_retries_with_pending_edits() -> TestResult {
    let dir = Folder::new();
    let db = DatabaseStore::new(dir.env("SQLite"))?;
    let time = |h: i64| DbTimestamp(1_735_689_600 + h * 3600);
    let mut p = provider(&db)?;
    for h in 0..6 {
        p.update_value(
            &time(h).to_datetime()?,
            vec![("power_w".into(), 1.0.into())],
        )?;
    }
    p.save()?;
    let mut p = provider(&db)?;
    p.delete_by_datetime(Some(&time(1).to_datetime()?), Some(&time(2).to_datetime()?))?;
    p.update_value(
        &time(3).to_datetime()?,
        vec![("power_w".into(), 3.0.into())],
    )?;
    p.update_value(
        &time(5).to_datetime()?,
        vec![("power_w".into(), 5.0.into())],
    )?;
    let extra = DbTimestamp(time(2).0 + 1);
    p.update_value(&extra.to_datetime()?, vec![("power_w".into(), 2.5.into())])?;
    let mut conn = sqlite_connection(&dir)?;
    conn.execute(
        "CREATE TRIGGER reject_vacuum BEFORE DELETE ON records
         WHEN CAST(OLD.key AS TEXT) = '20250101T030000Z'
         BEGIN SELECT RAISE(ABORT, 'vacuum failed'); END",
        &[],
    )?;
    assert_eq!(
        p.db_vacuum(Some(1), None).unwrap_err().message,
        "vacuum failed"
    );
    assert_eq!(provider(&db)?.db_count_records()?, 4);
    assert_eq!(p.db_count_records()?, 5);
    assert!(p.get_by_datetime(&time(0).to_datetime()?, None)?.is_none());
    assert!(py_eq(
        &p.key_to_value("power_w", &time(3).to_datetime()?, None)?,
        &3.0.into()
    ));
    conn.execute("DROP TRIGGER reject_vacuum", &[])?;
    assert_eq!(p.db_vacuum(Some(1), None)?, 3);
    assert_eq!(p.db_count_records()?, 2);
    let mut fresh = provider(&db)?;
    assert_eq!(fresh.db_count_records()?, 2);
    assert!(py_eq(
        &fresh.key_to_value("power_w", &time(5).to_datetime()?, None)?,
        &5.0.into()
    ));
    Ok(())
}

#[test]
fn resampling_and_compaction_preserve_page_crossing_gaps_and_late_nans() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.batch_size = 64;
    env.database.compression_level = 0;
    let db = DatabaseStore::new(env)?;
    let mut writer = provider(&db)?;
    let start = DbTimestamp(1_735_689_600);
    let at = |i: i64| DbTimestamp(start.0 + i * 60).to_datetime();
    let mut indexes = Vec::new();
    let mut values = Vec::new();
    // A long gap straddles the 128th output bucket. Compaction must interpolate
    // using the observations on both sides before writing the first page.
    for i in (0..3000).filter(|i| !(1820..2010).contains(i)) {
        let v = if i == 2999 {
            f64::NAN
        } else {
            (i as f64) / 7.0
        };
        writer.update_value(&at(i)?, vec![("power_w".into(), v.into())])?;
        indexes.push(instant_us(&at(i)?)?);
        values.push(v);
    }
    writer.save()?;
    let mut p = provider(&db)?;
    let interval = common::duration(&"15 minutes".into())?;
    for method in ["first", "mean", "interval_mean"] {
        let query = SeriesQuery {
            interval: Some(interval.clone()),
            fill_method: Some("none".into()),
            resample_method: method.into(),
            dropna: false,
            ..Default::default()
        };
        let observed = p.key_to_series("power_w", &query)?;
        let aggregate = match method {
            "first" => resample::first,
            "mean" => resample::mean,
            _ => resample::interval_mean,
        };
        let expected = aggregate(
            &indexes,
            &Column::Float(values.clone()),
            900_000_000,
            start.instant(),
        )?;
        assert_eq!(observed.index, expected.index);
        for (a, b) in observed
            .values
            .as_floats()
            .iter()
            .zip(expected.values.as_floats())
        {
            assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()));
        }
    }
    let end = at(2985)?;
    let expected = p.key_to_series(
        "power_w",
        &SeriesQuery {
            start: Some(at(0)?),
            end: Some(end.clone()),
            interval: Some(interval.clone()),
            align_to_interval: true,
            ..Default::default()
        },
    )?;
    let tiers = [(common::duration(&"0 seconds".into())?, interval)];
    let mut cold = provider(&db)?;
    assert_eq!(cold.db_compact(Some(&tiers))?, indexes.len() - 15);
    let mut after = provider(&db)?;
    let actual = after.key_to_raw_series("power_w", None, Some(&end), false)?;
    assert_eq!(actual.index, expected.index);
    assert_eq!(actual.values.as_floats(), expected.values.as_floats());
    assert_eq!(after.db_compact(Some(&tiers))?, 0);
    Ok(())
}

#[test]
fn large_values_limit_clean_bytes_even_for_few_rows() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.compression_level = 0;
    let db = DatabaseStore::new(env)?;
    let mut seq = provider(&db)?;
    let dt = |i: i64| DbTimestamp(1_750_000_000 + i).to_datetime();
    let wide = "x".repeat(300_000);
    for i in 0..32 {
        seq.update_value(
            &dt(i)?,
            vec![
                ("label".into(), Value::from(wide.as_str())),
                ("power_w".into(), (i as f64).into()),
            ],
        )?;
    }
    assert_eq!(seq.db_save_records()?, 32);
    assert!(seq.len() < 32);
    let mut cold = provider(&db)?;
    assert!(cold.load()?);
    assert!((1..32).contains(&cold.len()));
    assert_eq!(
        cold.record_at(cold.len() - 1)
            .unwrap()
            .date_time()
            .unwrap()
            .int_timestamp()?,
        1_750_000_031
    );
    cold.update_value(&dt(0)?, vec![("power_w".into(), (-1.0).into())])?;
    assert_eq!(cold.key_to_lists("power_w", None, None, true)?.1.len(), 32);
    assert!(cold.len() < 32);
    assert!(cold.records().is_err());
    assert_eq!(cold.db_save_records()?, 1);
    let mut fresh = provider(&db)?;
    assert!(py_eq(
        &fresh.key_to_value("power_w", &dt(0)?, None)?,
        &(-1.0).into()
    ));
    assert_eq!(
        fresh.key_to_value("label", &dt(0)?, None)?.as_str_like(),
        Some(wide.as_str())
    );
    Ok(())
}

#[test]
fn pending_range_deletions_skip_pages_at_both_ends() -> TestResult {
    let dir = Folder::new();
    let mut env = dir.env("SQLite");
    env.database.batch_size = 100;
    let db = DatabaseStore::new(env)?;
    let mut writer = provider(&db)?;
    let time = |i| DbTimestamp(1_750_000_000_i64 + i);
    for i in 0_i64..600 {
        writer.update_value(
            &time(i).to_datetime()?,
            vec![("power_w".into(), 1.0.into())],
        )?;
    }
    writer.db_save_records()?;
    let mut seq = provider(&db)?;
    let (a, b) = (time(256_i64).to_datetime()?, time(300_i64).to_datetime()?);
    assert_eq!(seq.delete_by_datetime(None, Some(&a))?, 256);
    assert_eq!(seq.delete_by_datetime(None, Some(&a))?, 0);
    assert_eq!(seq.delete_by_datetime(Some(&b), None)?, 300);
    assert_eq!(seq.len(), 0);
    assert_eq!(
        seq.db_timestamp_range()?,
        (Some(time(256_i64)), Some(time(299_i64)))
    );
    assert_eq!(seq.db_count_records()?, 44);
    assert_eq!(provider(&db)?.db_count_records()?, 600);
    seq.db_save_records()?;
    assert_eq!(provider(&db)?.db_count_records()?, 44);
    Ok(())
}

#[test]
fn active_reader_can_delay_wal_without_disabling_durable_writes() -> TestResult {
    use eos_database::sqlite3::SqlValue;
    let folder = Folder::new();
    let mut db = Database::new(folder.env("SQLite"));
    db.open(None)?;
    let mut reader = sqlite_connection(&folder)?;
    let mut writer = sqlite_connection(&folder)?;
    reader.execute("BEGIN", &[])?;
    reader.execute("SELECT COUNT(*) FROM records", &[])?;
    writer.execute("PRAGMA busy_timeout=0", &[])?;
    writer.enable_local_wal()?;
    assert_eq!(
        writer.execute("PRAGMA journal_mode", &[])?,
        [vec![SqlValue::Text("delete".into())]]
    );
    reader.rollback()?;
    writer.execute("CREATE TABLE probe (value INTEGER)", &[])?;
    writer.enable_local_wal()?;
    assert_eq!(
        writer.execute("PRAGMA journal_mode", &[])?,
        [vec![SqlValue::Text("wal".into())]]
    );
    Ok(())
}

/// Upstream overwrites the unreadable record with the compacted one of its bucket.
#[test]
fn compaction_and_vacuum_keep_unreadable_records() -> TestResult {
    let minute = |m: i64| DbTimestamp(1_735_689_600 + m * 60); // 2025-01-01T00:00Z
    // Few records, which compaction moves to their buckets, and many, which it resamples.
    for (minutes, compacted) in [
        (vec![2, 20, 50, 301], vec![2, 15, 45, 301]),
        (
            (1..=301).filter(|m| ![20, 60].contains(m)).collect(),
            (1..15)
                .chain([15, 30, 45])
                .chain(61..75)
                .chain((75..180).step_by(15))
                .chain(180..=301)
                .collect::<Vec<_>>(),
        ),
    ] {
        let dir = Folder::new();
        let env = dir.env("SQLite");
        let db = DatabaseStore::new(env.clone())?;
        let mut p = provider(&db)?;
        for &m in &minutes {
            p.update_value(
                &minute(m).to_datetime()?,
                vec![("power_w".into(), (m as f64).into())],
            )?;
        }
        p.save()?;
        // Two have the key of a bucket, one is within a bucket.
        let mut disk = Database::new(env);
        let damaged: Vec<_> = [0, 20, 60]
            .into_iter()
            .filter(|m| !minutes.contains(m))
            .map(|m| {
                (
                    minute(m).to_string().into_bytes(),
                    format!("bad {m}").into_bytes(),
                )
            })
            .collect();
        disk.save_records(&damaged, Some("LoadImport"))?;
        let mut p = provider(&db)?;
        let tier = [(
            common::duration(&"2 hours".into())?,
            common::duration(&"15 minutes".into())?,
        )];
        assert!(p.db_compact(Some(&tier))? > 0);
        let kept: Vec<_> = p
            .records()?
            .iter()
            .map(|row| DbTimestamp::from_datetime(row.date_time().unwrap()))
            .collect::<Result<_, _>>()?;
        assert_eq!(kept, compacted.into_iter().map(minute).collect::<Vec<_>>());
        let stored = |disk: &mut Database| -> Result<Vec<_>, Box<dyn std::error::Error>> {
            let mut rows = disk.iterate_records(None, None, Some("LoadImport"), false)?;
            rows.retain(|(_, bytes)| bytes.starts_with(b"bad"));
            Ok(rows)
        };
        assert_eq!(stored(&mut disk)?, damaged);
        // As upstream, a vacuum by age removes only what it can read.
        assert!(p.db_vacuum(Some(1), None)? > 0);
        assert_eq!(p.db_timestamp_range()?.1, Some(minute(301)));
        assert_eq!(stored(&mut disk)?, damaged);
    }
    Ok(())
}

#[test]
fn a_broken_file_never_replaces_one_set_aside_before() -> TestResult {
    use eos_time::context::{Clock, Context, Environ, with_context};
    use eos_time::tzdb::TzSource;
    let clock = Clock::Frozen(1_735_740_000_000_000); // 2025-01-01T14:00:00Z
    with_context(
        Context::new(TzSource::Bundled, Environ::tz("UTC"), clock),
        || {
            let dir = Folder::new();
            let folder = eos_core::pathlib::PyPath::new(dir.0.to_str().unwrap());
            for text in ["{first", "{second", "{third"] {
                std::fs::write(dir.0.join("measurement.json"), text)?;
                let settings = SequenceSettings::default();
                let mut m = Measurement::with_settings(&meter(), &[], settings)?;
                let (loaded, reports) = errors(|| m.load(&Fs::new(&dir.0), Some(&folder)));
                assert!(!loaded?);
                assert_eq!(reports.len(), 1);
                let kept = reports[0]
                    .strip_prefix("Cannot load measurements, keeping the file as '")
                    .and_then(|rest| rest.strip_suffix("'"))
                    .expect("the name of the kept file");
                assert_eq!(std::fs::read_to_string(kept)?, text);
                assert!(!dir.0.join("measurement.json").exists());
            }
            for (suffix, text) in [("", "{first"), ("-1", "{second"), ("-2", "{third")] {
                let name = format!("measurement.json.invalid-20250101T140000{suffix}");
                assert_eq!(std::fs::read_to_string(dir.0.join(name))?, text);
            }
            Ok(())
        },
    )
}

#[test]
fn a_resampled_text_is_shared_and_its_answer_is_bounded() -> TestResult {
    let text = "x".repeat(1024);
    let start = datetime("2025-01-01T00:00Z", "UTC")?;
    let mut seq = DataSequence::new(parity_record(None), "weather");
    seq.update_value(&start, vec![("label".into(), text.clone().into())])?;
    let query = |end: &str| -> Result<SeriesQuery, Box<dyn std::error::Error>> {
        Ok(SeriesQuery {
            start: Some(start.clone()),
            end: Some(datetime(end, "UTC")?),
            interval: Some(common::duration(&"1 minute".into())?),
            ..SeriesQuery::default()
        })
    };
    let short = query("2025-01-01T02:00Z")?;
    let Column::Str(texts) = seq.key_to_series("label", &short)?.values else {
        panic!("a column of text");
    };
    let first = texts[0].as_ref().unwrap();
    assert_eq!((texts.len(), &**first), (120, text.as_str()));
    for other in &texts {
        assert!(std::sync::Arc::ptr_eq(first, other.as_ref().unwrap()));
    }
    // 86,400 slots of a kilobyte are more than 64 MiB.
    let long = query("2025-03-02T00:00Z")?;
    let refused = |seq: &mut DataSequence| {
        let error = seq.key_to_series("label", &long).unwrap_err();
        assert_eq!(error.class, "NotSupported");
        assert!(error.message.contains("bytes of text"), "{}", error.message);
        assert!(seq.key_to_array("label", &long).is_err());
    };
    refused(&mut seq);
    // A column of numbers and text is one of objects.
    seq.update_value(
        &datetime("2025-03-01T23:59Z", "UTC")?,
        vec![("label".into(), "1".into())],
    )?;
    refused(&mut seq);
    // Only the answer counts, not what is filled before it.
    let mut late = query("2025-03-01T02:00Z")?;
    late.start = Some(datetime("2025-03-01T00:00Z", "UTC")?);
    assert_eq!(seq.key_to_series("label", &late)?.len(), 120);
    Ok(())
}

#[test]
fn the_text_of_a_data_frame_is_bounded() -> TestResult {
    use eos_data::{container::DataContainer, provider::Provider, record::RecordClass};
    use eos_pydantic::schema::{Field, Type};
    let class = RecordClass::new("TextRecord", None, &[], |builder| {
        ["sky", "wind"].iter().fold(builder, |builder, name| {
            let optional = Type::Optional(Box::new(Type::Str));
            builder.field(name, optional, Field::default(Value::None))
        })
    });
    let mut group = DataContainer::new(vec![Box::new(Provider::new(
        "Text",
        class,
        |(): &()| true,
        |_, (), _| Ok(()),
    ))]);
    let start = datetime("2025-01-01T00:00Z", "UTC")?;
    let text = Value::from("x".repeat(1024));
    group.provider_by_id("Text")?.sequence_mut().update_value(
        &start,
        vec![("sky".into(), text.clone()), ("wind".into(), text)],
    )?;
    let query = SeriesQuery {
        start: Some(start),
        end: Some(datetime("2025-01-28T00:00Z", "UTC")?),
        interval: Some(common::duration(&"1 minute".into())?),
        ..SeriesQuery::default()
    };
    // 38,880 slots of a kilobyte: one column fits, two do not.
    let keys = ["sky".to_owned(), "wind".to_owned()];
    assert!(group.keys_to_dataframe(&(), &keys[..1], &query).is_ok());
    let error = group.keys_to_dataframe(&(), &keys, &query).unwrap_err();
    assert_eq!(error.class, "NotSupported");
    Ok(())
}

/// `to_wall_datetime` and `_localize_import_index`: no caller of the server passes a
/// date-time without a time zone, `to_dataframe` and the models make them aware.
#[test]
fn a_naive_start_is_local_and_a_naive_index_is_refused() -> TestResult {
    use eos_data::import::{Frame, FrameColumn, ImportOptions};
    use eos_pydantic_time::objects::from_datetime;
    let naive = datetime("2025-07-01T08:00Z", "UTC")?.naive();
    let settings = SequenceSettings {
        timezone: Some("Europe/Berlin".into()),
        ..SequenceSettings::default()
    };
    let mut seq = DataSequence::new(parity_record(None), "load");
    seq.settings = settings;
    let data = Value::Dict(eos_pydantic::value::Dict::from_str_pairs(vec![
        ("start_datetime".into(), from_datetime(naive.clone())),
        ("power_w".into(), Value::List(vec![1.0.into()])),
    ]));
    seq.import_from_dict(&data, &ImportOptions::default())?;
    let expected = DbTimestamp::from_datetime(&datetime("2025-07-01T06:00Z", "UTC")?)?;
    assert_eq!(seq.db_timestamp_range()?.0, Some(expected));
    let frame = Frame {
        index: Some(vec![naive]),
        columns: vec![FrameColumn {
            name: "power_w".into(),
            values: Column::Float(vec![2.0]),
            datetime: false,
        }],
    };
    let error = seq
        .import_from_dataframe(&frame, &ImportOptions::default())
        .unwrap_err();
    assert_eq!(error.class, "NotSupported");
    assert_eq!(seq.db_count_records()?, 1);
    Ok(())
}
