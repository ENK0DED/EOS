//! DatabaseRecordProtocolMixin bookkeeping and data conversion limits.
mod common;
use common::{datetime, parity_record};
use eos_data::sequence::DataSequence;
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
    timestamp::{Bound, instant_us},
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
        assert!(m.report_conversion_failure("test"));
        let settings = SequenceSettings {
            timezone: Some("Europe/Berlin".into()),
            keep_duration_h: Some(48),
            autosave_interval_sec: Some(20),
        };
        m.reconfigure(&updated, &["soc".into()], settings)?;
        assert!(!m.report_conversion_failure("test"));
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

#[test]
fn persisted_windows_metadata_vacuum_and_deletions() -> TestResult {
    let dir = Folder::new();
    let times = (0..6)
        .map(|h| datetime(&format!("2025-01-01T0{h}:00Z"), "UTC"))
        .collect::<Result<Vec<_>, _>>()?;
    for backend in ["SQLite", "LMDB"] {
        let env = dir.env(backend);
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
        assert_eq!(p.db_vacuum(None, None)?, 3);
        assert_eq!(p.db_count_records()?, 2);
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
            &Value::List(vec![4.0.into(), 5.0.into()])
        ));
        assert_eq!(p.db_vacuum(Some(0), None)?, 2);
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
    assert!(p.load().is_err());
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

#[test]
fn failed_sqlite_transactions_leave_writes_and_tombstones_retryable() -> TestResult {
    use eos_database::sqlite3::Connection;
    use std::os::unix::ffi::OsStrExt;
    let dir = Folder::new();
    let env = dir.env("SQLite");
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    let mut conn = Connection::connect(
        env.data_folder_path
            .join("db/sqlitedatabase/data.db")
            .as_os_str()
            .as_bytes(),
    )?;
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
fn changing_compression_and_folder_preserves_records() -> TestResult {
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
    assert!(
        db.reconfigure(&model(database_common_settings(), "{}"))
            .is_err()
    );
    p.update_value(&b, vec![("power_w".into(), 21.75.into())])?;
    let new = DatabaseStore::configured(dir.0.join("other"), &cfg)?;
    p.replace_store(new.store("LoadImport")?)?;
    assert_eq!(p.db_count_records()?, 2);
    assert_eq!(p.db_save_records()?, 2);
    let mut old = provider(&db)?;
    assert!(old.get_nearest_by_datetime(&a, None)?.is_some());
    assert_eq!(old.len(), 2);
    db.close()?;
    let mut disk = Database::new(env);
    let raw = disk.iterate_records(None, None, Some("LoadImport"), false)?;
    assert!(raw[0].1.starts_with(b"\x1f\x8b"));
    assert!(raw[1].1.starts_with(b"\x80\x05"));
    assert!(provider(&new)?.load()?);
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
fn corrupt_record_does_not_partially_populate_the_cache() -> TestResult {
    let dir = Folder::new();
    let env = dir.env("SQLite");
    let db = DatabaseStore::new(env.clone())?;
    let mut p = provider(&db)?;
    let t = datetime("2025-01-01T00:00Z", "UTC")?;
    p.update_value(&t, vec![("power_w".into(), 2.0.into())])?;
    assert!(p.save()?);
    let mut disk = Database::new(env);
    let (_, raw) = disk
        .iterate_records(None, None, Some("LoadImport"), false)?
        .remove(0);
    // A valid record stored under a different second, followed by two forms
    // of corrupt data that must be refused without expanding the whole range.
    for bad in [raw, b"\x80\x05]\x94h\x00a.".to_vec(), b"\x1f\x8b".to_vec()] {
        disk.save_records(&[(b"20250701T000000Z".to_vec(), bad)], Some("LoadImport"))?;
        let mut cold = provider(&db)?;
        assert!(cold.load().is_err());
        assert!(cold.is_empty());
        assert!(cold.get_by_datetime(&t, None)?.is_some());
    }
    disk.set_metadata(Some(b"broken"), Some("LoadImport"))?;
    assert!(db.store("LoadImport").is_err());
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
