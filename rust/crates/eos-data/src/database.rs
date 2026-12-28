//! Storage operations of core/databaseabc.py over the shared core/database.py backend.
//! The sequence owns the record index and dirty flags. Only bytes and keys cross
//! the database boundary, so no second copy of the record protocol is needed.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use eos_database::{
    backend::{DatabaseConfig, KeyBound, MAX_RECORD_BYTES, Stat},
    compression::gzip_decompress_limited,
    database::{Backend, Database, DatabaseEnv},
    pickle::{self, PyInt, Value as Pickled, convert},
    records::Storage,
    settings::database_config,
};
use eos_pydantic::value::{Dict, Int, Value};
use eos_pydantic_time::objects::{as_datetime, from_datetime};
use eos_time::tz::TzArg;

use crate::{
    DataError, Result,
    record::DATE_TIME,
    sequence::{SequenceSettings, parse_db_timestamp},
    store::{MAX_RANGE_BYTES, RecordStore, Visitor, batch_size, range_too_large},
    timestamp::{Bound, DbTimestamp, iso_string, now},
};

/// A single database shared by measurements and all prediction providers on
/// the owning thread. Each sequence obtains a handle with [`Self::store`].
#[derive(Clone, Debug)]
pub struct DatabaseStore(Rc<RefCell<Database>>);

impl DatabaseStore {
    /// Open the backend in the configured data folder. Disabled providers do no I/O.
    ///
    /// # Errors
    /// Invalid provider or backend open error.
    pub fn new(env: DatabaseEnv) -> Result<Self> {
        let mut db = Database::new(env);
        db.open(None)?;
        if let Backend::Sqlite(sqlite) = db.backend_mut() {
            sqlite.enable_local_wal()?;
        }
        Ok(Self(Rc::new(RefCell::new(db))))
    }

    /// Build a shared database from the resolved folder and validated database section.
    ///
    /// # Errors
    /// Invalid settings or backend open error.
    pub fn configured(folder: impl Into<PathBuf>, settings: &Value) -> Result<Self> {
        Self::new(DatabaseEnv {
            data_folder_path: folder.into(),
            database: database_config(settings)?,
        })
    }

    /// Keep the configured retention and save intervals after a failed startup open.
    ///
    /// # Errors
    /// Invalid database settings still fail validation.
    pub fn disabled(folder: impl Into<PathBuf>, settings: &Value) -> Result<Self> {
        let mut database = database_config(settings)?;
        database.provider = None;
        Self::new(DatabaseEnv {
            data_folder_path: folder.into(),
            database,
        })
    }

    /// Apply new database settings to all attached handles. Refresh each sequence's
    /// reporting and retention settings with [`Self::sequence_settings`] too.
    ///
    /// # Errors
    /// Invalid settings. The current provider stays active until restart.
    pub fn reconfigure(&self, settings: &Value) -> Result<()> {
        let mut config = database_config(settings)?;
        let mut db = self.0.borrow_mut();
        config.provider.clone_from(&db.config.database.provider);
        db.config.database = config;
        Ok(())
    }

    /// The common sequence settings, including the installation's zone.
    #[must_use]
    pub fn sequence_settings(&self, timezone: Option<String>) -> SequenceSettings {
        let config = &self.0.borrow().config.database;
        SequenceSettings {
            timezone,
            keep_duration_h: config.keep_duration_h,
            autosave_interval_sec: config.autosave_interval_sec,
        }
    }

    /// Prepare a namespace and its metadata. Returns `None` for NoDB and null.
    ///
    /// # Errors
    /// Backend and metadata errors.
    pub fn store(&self, namespace: &str) -> Result<Option<Box<dyn RecordStore>>> {
        let mut db = self.0.borrow_mut();
        if matches!(db.config.database.provider.as_deref(), None | Some("NoDB")) {
            return Ok(None);
        }
        db.open(Some(namespace))?;
        metadata(&mut db, namespace)?;
        let autosave = db.config.database.autosave_interval_sec;
        // The bracket without a partner is the reference's.
        eos_log::info!(
            "core.databaseabc",
            "Initialized Database:{namespace} storage at {} autosave_interval_sec={})",
            db.storage_path_text(),
            autosave.map_or_else(|| "None".to_owned(), |s| s.to_string())
        );
        Ok(Some(Box::new(Handle(self.0.clone()))))
    }

    /// Close the backend after the sequences have saved their pending changes.
    ///
    /// # Errors
    /// The backend's close error.
    pub fn close(&self) -> Result<()> {
        Ok(self.0.borrow_mut().close()?)
    }
}

/// Writes records and deletions over a connection of its own, on any thread.
///
/// # Errors
/// Backend errors. Repeating the write is safe.
pub(crate) fn write_separately(
    env: DatabaseEnv,
    namespace: &str,
    records: Vec<(DbTimestamp, Value)>,
    deleted: &[DbTimestamp],
) -> Result<()> {
    let store = DatabaseStore::new(env)?;
    store.0.borrow_mut().open(Some(namespace))?;
    let mut handle = Handle(store.0.clone());
    let count = records.len();
    if handle.save_records(namespace, records)? != count {
        return Err(DataError::runtime("Incomplete database write"));
    }
    handle.delete_records(namespace, deleted)?;
    store.close()
}

struct Handle(Rc<RefCell<Database>>);

fn key(bound: Bound) -> Option<KeyBound> {
    match bound {
        // The exclusive upper bound after year 9999 sorts after every valid key.
        Bound::At(ts) if ts.0 > 253_402_300_799 => Some(KeyBound::Key(vec![0xff])),
        Bound::At(ts) if ts.0 < -62_135_596_800 => Some(KeyBound::Key(vec![0])),
        Bound::At(ts) => Some(KeyBound::Key(ts.to_string().into_bytes())),
        Bound::Start | Bound::End => None,
    }
}

fn timestamp(key: &[u8]) -> Result<DbTimestamp> {
    std::str::from_utf8(key)
        .ok()
        .and_then(parse_db_timestamp)
        .ok_or_else(|| DataError::value("Invalid database timestamp"))
}

fn count(value: i64) -> Result<usize> {
    usize::try_from(value).map_err(|_| DataError::runtime("Invalid database record count"))
}

fn stat(value: Stat) -> Value {
    match value {
        Stat::None => Value::None,
        Stat::Bool(b) => b.into(),
        Stat::Int(i) => i.into(),
        Stat::Float(f) => f.into(),
        Stat::Str(s) => s.into(),
        Stat::Map(pairs) => Value::Dict(Dict::from_str_pairs(
            pairs.into_iter().map(|(k, v)| (k, stat(v))).collect(),
        )),
    }
}

// Bound single-record expansion, including repeated references inside a pickle.
const MAX_DECODE_BYTES: usize = 128 << 20;
const MAX_DEPTH: usize = 32;

fn too_large() -> DataError {
    DataError::not_supported("Database record exceeds the loading budget")
}

fn charge(left: &mut usize, bytes: usize) -> Result<()> {
    *left = left.checked_sub(bytes).ok_or_else(too_large)?;
    Ok(())
}

fn decode(value: &Pickled, depth: usize, left: &mut usize) -> Result<Value> {
    if depth > MAX_DEPTH {
        return Err(too_large());
    }
    charge(left, std::mem::size_of::<Value>())?;
    Ok(match value {
        Pickled::None => Value::None,
        Pickled::Bool(b) => Value::Bool(*b),
        Pickled::Int(PyInt::Small(n)) => Value::from(*n),
        Pickled::Int(PyInt::Big(n)) => {
            charge(left, n.bits() as usize / 8 + 1)?;
            Value::Int(Int::from_big(n.clone()))
        }
        Pickled::Float(x) => Value::Float(*x),
        Pickled::Float64(x) => Value::Float(**x),
        Pickled::Str(s) => {
            charge(left, s.text.len())?;
            Value::Str(s.text.clone())
        }
        Pickled::DateTime(_) => from_datetime(convert::value_datetime(value)?),
        Pickled::Enum(m) => decode(&m.value, depth + 1, left)?,
        Pickled::List(list) => {
            let mut out = Vec::new();
            for item in list.items.borrow().iter() {
                out.push(decode(item, depth + 1, left)?);
            }
            Value::List(out)
        }
        Pickled::Dict(dict) => {
            let mut out = Dict::new();
            for (key, value) in dict.items.borrow().iter() {
                let key = key
                    .as_str()
                    .ok_or_else(|| DataError::type_error("Expected string database key"))?;
                charge(left, std::mem::size_of::<Value>() + key.len())?;
                out.insert(Value::from(key), decode(value, depth + 1, left)?);
            }
            Value::Dict(out)
        }
        _ => return Err(DataError::type_error("Unsupported database value")),
    })
}

fn encode(value: &Value, depth: usize) -> Result<Pickled> {
    if depth > MAX_DEPTH {
        return Err(too_large());
    }
    Ok(match value {
        Value::None => Pickled::None,
        Value::Bool(b) => Pickled::Bool(*b),
        Value::Int(Int::Small(i)) => Pickled::int(*i),
        Value::Int(Int::Big(i)) => Pickled::Int(PyInt::Big(i.clone())),
        Value::Float(f) => Pickled::Float(*f),
        Value::Str(s) => Pickled::str(s),
        Value::Enum(m) => encode(m.value(), depth + 1)?,
        Value::List(items) => Pickled::list(
            items
                .iter()
                .map(|v| encode(v, depth + 1))
                .collect::<Result<_>>()?,
        ),
        Value::Dict(dict) if dict.len() > pickle::MAX_RECORD_FIELDS => return Err(too_large()),
        Value::Dict(dict) => Pickled::dict(
            dict.iter()
                .map(|(k, v)| {
                    let key = k
                        .as_str_like()
                        .ok_or_else(|| DataError::type_error("Expected string database key"))?;
                    Ok((Pickled::str(key), encode(v, depth + 1)?))
                })
                .collect::<Result<_>>()?,
        ),
        _ => {
            let dt = as_datetime(value)
                .ok_or_else(|| DataError::type_error("Unsupported database value"))?;
            convert::datetime_value(dt)?
        }
    })
}

/// A stored record with the bytes it takes, raw and expanded.
fn read(bytes: Option<Vec<u8>>) -> Result<(Value, usize)> {
    let bytes = bytes.ok_or_else(too_large)?;
    let raw = if bytes.starts_with(b"\x1f\x8b") {
        gzip_decompress_limited(&bytes, MAX_RECORD_BYTES)?
    } else {
        bytes
    };
    let mut left = MAX_DECODE_BYTES;
    let record = decode(&pickle::loads_record(&raw)?, 0, &mut left)?;
    Ok((record, raw.len() + MAX_DECODE_BYTES - left))
}

/// `_db_serialize_record`: the date-time in UTC. Pickle drops the fold of a local time,
/// the two hours of a clock change would collapse.
fn in_utc(mut record: Value) -> Result<Value> {
    if let Value::Dict(fields) = &mut record
        && let Some(dt) = fields.get_str(DATE_TIME).and_then(as_datetime)
    {
        let utc = from_datetime(dt.in_timezone(&TzArg::Name("UTC".into()))?);
        fields.insert(DATE_TIME.into(), utc);
    }
    Ok(record)
}

fn dump(value: &Value, protocol: u8) -> Result<Vec<u8>> {
    let bytes = pickle::dumps(&encode(value, 0)?, protocol)?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn metadata(db: &mut Database, ns: &str) -> Result<Dict> {
    if let Some(raw) = db.get_metadata(Some(ns))? {
        if raw.len() > MAX_RECORD_BYTES {
            return Err(too_large());
        }
        let mut remaining = MAX_RECORD_BYTES;
        let Value::Dict(fields) = decode(&pickle::loads_record(&raw)?, 0, &mut remaining)? else {
            return Err(DataError::type_error("Invalid database metadata"));
        };
        return Ok(fields);
    }
    let provider = if ns == "Measurement" { "unknown" } else { ns };
    let fields = Dict::from_str_pairs(vec![
        ("version".into(), 1.into()),
        ("created".into(), iso_string(&now()?)?.into()),
        ("provider_id".into(), provider.into()),
        ("compression".into(), db.compression().into()),
        ("backend".into(), Value::from("Database")),
    ]);
    write_metadata(db, ns, fields.clone())?;
    Ok(fields)
}

fn write_metadata(db: &mut Database, ns: &str, fields: Dict) -> Result<()> {
    let bytes = dump(&Value::Dict(fields), pickle::DEFAULT_PROTOCOL)?;
    Ok(db.set_metadata(Some(&bytes), Some(ns))?)
}

impl RecordStore for Handle {
    fn load_range(
        &mut self,
        ns: &str,
        start: Bound,
        end: Bound,
    ) -> Result<Vec<(DbTimestamp, Value)>> {
        let mut rows = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.scan(ns, start, end, false, &mut |ts, record, cost| {
            if let Ok(record) = record {
                remaining = remaining.checked_sub(cost).ok_or_else(range_too_large)?;
                rows.push((ts, record));
            }
            Ok(true)
        })?;
        Ok(rows)
    }

    fn timestamps(
        &mut self,
        ns: &str,
        start: Bound,
        end: Bound,
        limit: usize,
    ) -> Result<Vec<DbTimestamp>> {
        self.timestamp_page(ns, start, end, false, limit)
    }

    fn timestamp_page(
        &mut self,
        ns: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<DbTimestamp>> {
        if start >= end {
            return Ok(Vec::new());
        }
        let mut db = self.0.borrow_mut();
        let Backend::Sqlite(sqlite) = db.ensure_open(Some(ns))? else {
            return Ok(Vec::new());
        };
        sqlite
            .timestamp_page(key(start).as_ref(), key(end).as_ref(), ns, reverse, limit)?
            .into_iter()
            .map(|k| timestamp(&k))
            .collect()
    }

    fn scan(
        &mut self,
        ns: &str,
        mut start: Bound,
        mut end: Bound,
        reverse: bool,
        visit: Visitor<'_>,
    ) -> Result<()> {
        let page_size = batch_size(self.config().as_ref()).min(64);
        while start < end {
            let page = self
                .0
                .borrow_mut()
                .ensure_open(Some(ns))?
                .get_mut()
                .record_page(
                    key(start).as_ref(),
                    key(end).as_ref(),
                    ns,
                    reverse,
                    page_size,
                )?;
            let finished = page.len() < page_size;
            for (k, bytes) in page {
                let ts = timestamp(&k)?;
                if Bound::At(ts) < start || Bound::At(ts) >= end {
                    return Err(DataError::value("Unordered database timestamp"));
                }
                if reverse {
                    end = Bound::At(ts);
                } else {
                    start = Bound::At(ts.after());
                }
                let (record, cost) = match read(bytes) {
                    Ok((record, cost)) => (Ok(record), cost),
                    Err(error) => (Err(error), 0),
                };
                if !visit(ts, record, cost)? {
                    return Ok(());
                }
            }
            if finished {
                break;
            }
        }
        Ok(())
    }

    fn edge(
        &mut self,
        ns: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
    ) -> Result<Option<DbTimestamp>> {
        Ok(self
            .timestamp_page(ns, start, end, reverse, 1)?
            .first()
            .copied())
    }

    fn save_records(&mut self, ns: &str, records: Vec<(DbTimestamp, Value)>) -> Result<usize> {
        let mut db = self.0.borrow_mut();
        let batch = batch_size(Some(&db.config.database));
        let mut saved = 0;
        let mut rows = Vec::new();
        for (ts, record) in records {
            let raw = dump(&in_utc(record)?, pickle::HIGHEST_PROTOCOL)?;
            let bytes = db.serialize_data(&raw)?;
            if bytes.len() > MAX_RECORD_BYTES {
                return Err(too_large());
            }
            rows.push((ts.to_string().into_bytes(), bytes));
            if rows.len() == batch {
                saved += count(db.save_records(&rows, Some(ns))?)?;
                rows.clear();
            }
        }
        if !rows.is_empty() {
            saved += count(db.save_records(&rows, Some(ns))?)?;
        }
        Ok(saved)
    }

    fn delete_records(&mut self, ns: &str, timestamps: &[DbTimestamp]) -> Result<usize> {
        let keys: Vec<_> = timestamps
            .iter()
            .map(|ts| ts.to_string().into_bytes())
            .collect();
        count(self.0.borrow_mut().delete_records(&keys, Some(ns))?)
    }

    fn count_records(&mut self, ns: &str, start: Bound, end: Bound) -> Result<usize> {
        if start >= end {
            return Ok(0);
        }
        count(self.0.borrow_mut().count_records(
            key(start).as_ref(),
            key(end).as_ref(),
            Some(ns),
        )?)
    }

    fn metadata(&mut self, ns: &str, key: &str) -> Result<Option<String>> {
        Ok(metadata(&mut self.0.borrow_mut(), ns)?
            .get_str(key)
            .and_then(Value::as_str_like)
            .map(str::to_owned))
    }

    fn set_metadata(&mut self, ns: &str, key: &str, value: &str) -> Result<()> {
        let mut db = self.0.borrow_mut();
        let mut fields = metadata(&mut db, ns)?;
        fields.insert(key.into(), value.into());
        write_metadata(&mut db, ns, fields)
    }

    fn backend_name(&self) -> &'static str {
        "Database"
    }
    fn storage_path(&self) -> String {
        self.0.borrow().storage_path_text()
    }
    fn compression(&self) -> bool {
        self.0.borrow().compression()
    }
    fn config(&self) -> Option<DatabaseConfig> {
        Some(self.0.borrow().config.database.clone())
    }

    fn database(&self) -> Option<DatabaseEnv> {
        Some(self.0.borrow().config.clone())
    }

    fn backend_stats(&mut self, ns: &str) -> Result<Vec<(String, Value)>> {
        Ok(self
            .0
            .borrow_mut()
            .get_backend_stats(Some(ns))?
            .into_iter()
            .map(|(k, v)| (k, stat(v)))
            .collect())
    }
}
