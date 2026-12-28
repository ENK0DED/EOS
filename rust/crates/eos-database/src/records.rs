//! `DatabaseRecordProtocolMixin` of `core/databaseabc.py`: records in memory, kept
//! sorted by their database timestamp, loaded lazily from and saved to a database.
//!
//! Python awaits the database, but nothing else runs between the steps of one call of
//! the mixin, so the port is synchronous. The `set`s of dirty, new and deleted
//! timestamps iterate in the order of the string hashes in Python (a per-process
//! seed); the port iterates them sorted. The order is seen only in the order of the
//! items a save hands to the database and in which of several re-timed records the
//! `RuntimeError` of `db_save_records` names. The log messages are not ported.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use eos_time::datetime::{DateTime, Units};
use eos_time::datetimeutil::{Formatted, Input, to_datetime, to_duration};
use eos_time::duration::Duration;
use eos_time::timedelta::Num;
use eos_time::tz::{self, TzArg};

use crate::backend::{
    DATABASE_METADATA_KEY, DatabaseConfig, KeyBound, KeyRange, Stat, Stats, update_stats,
};
use crate::error::{DbError, DbResult};
use crate::pickle::{self, Value};
use crate::timestamp::{TimeWindow, Timestamp, bisect_left, bisect_right};

/// A record held in memory: Python shares the object between `records`, the index and
/// its callers.
pub type Shared<R> = Rc<RefCell<R>>;

/// `DataRecordProtocol`: what the mixin needs of a record and of its class.
pub trait Record: Sized {
    /// `record.date_time`.
    fn date_time(&self) -> Option<DateTime>;

    /// `record.model_dump()` as the value `pickle.dumps` writes.
    ///
    /// # Errors
    ///
    /// As the record raises them.
    fn model_dump(&self) -> DbResult<Value>;

    /// `record_class()(**record_data)` of the value `pickle.loads` read.
    ///
    /// # Errors
    ///
    /// The `TypeError` of `**` for a value that is no mapping, and as the class raises
    /// them.
    fn from_dump(dump: &Value) -> DbResult<Self>;

    /// `record_class()(date_time=date_time, **values)`.
    ///
    /// # Errors
    ///
    /// As the class raises them.
    fn from_fields(date_time: DateTime, values: &[(String, Value)]) -> DbResult<Self>;

    /// `record[key]`.
    ///
    /// # Errors
    ///
    /// `KeyError` of a key the record does not have, and as the record raises them.
    fn get_item(&self, key: &str) -> DbResult<Value>;

    /// `record.date_time = date_time`.
    ///
    /// # Errors
    ///
    /// As the record raises them.
    fn set_date_time(&mut self, date_time: DateTime) -> DbResult<()>;

    /// `repr(record)`.
    fn repr(&self) -> String;
}

/// The `database` the mixin works with: the asynchronous `Database` of
/// `core/database.py`, whose calls the port makes in order.
pub trait Storage {
    /// `database.__class__.__name__`.
    fn class_name(&self) -> String;

    /// `database.is_open`.
    fn is_open(&self) -> bool;

    /// `database.compression`.
    fn compression(&self) -> bool;

    /// `str(database.storage_path)`.
    fn storage_path(&self) -> String;

    /// `await database.open(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn open(&mut self, namespace: Option<&str>) -> DbResult<()>;

    /// `await database.set_metadata(metadata, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()>;

    /// `await database.get_metadata(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>>;

    /// `await database.save_records(records, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64>;

    /// `await database.delete_records(keys, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64>;

    /// The items of `database.iterate_records(...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>>;

    /// `await database.count_records(start_key, end_key, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64>;

    /// `await database.get_key_range(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange>;

    /// `await database.get_backend_stats(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats>;

    /// `database.serialize_data(data)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn serialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>>;

    /// `database.deserialize_data(data)`.
    ///
    /// # Errors
    ///
    /// As the database raises them.
    fn deserialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>>;
}

/// `DatabaseRecordProtocolLoadPhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadPhase {
    /// Nothing loaded yet.
    None,
    /// A window is loaded.
    Initial,
    /// Everything is loaded.
    Full,
}

impl LoadPhase {
    /// The member name.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Initial => "INITIAL",
            Self::Full => "FULL",
        }
    }
}

/// The attributes the mixin keeps on the object (`self.records` and `self._db_*`).
#[derive(Debug)]
pub struct RecordState<R> {
    /// `records`, sorted by timestamp.
    pub records: Vec<Shared<R>>,
    /// `_db_record_index`.
    pub record_index: HashMap<String, Shared<R>>,
    /// `_db_sorted_timestamps`, beside `records`.
    pub sorted_timestamps: Vec<Timestamp>,
    /// `_db_load_phase`.
    pub load_phase: LoadPhase,
    /// `_db_loaded_range`.
    pub loaded_range: Option<(Timestamp, Timestamp)>,
    /// `_db_dirty_timestamps`.
    pub dirty_timestamps: BTreeSet<String>,
    /// `_db_new_timestamps`.
    pub new_timestamps: BTreeSet<String>,
    /// `_db_deleted_timestamps`.
    pub deleted_timestamps: BTreeSet<String>,
    /// `_db_version`.
    pub version: i64,
    /// `_db_metadata`: the dict, or what `pickle.loads` gave for it.
    pub metadata: Option<Value>,
    /// `_db_storage_initialized`.
    pub storage_initialized: bool,
    /// `_db_open_attempted`.
    pub open_attempted: bool,
    /// `_db_initialized`.
    pub initialized: bool,
}

impl<R> Default for RecordState<R> {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            record_index: HashMap::new(),
            sorted_timestamps: Vec::new(),
            load_phase: LoadPhase::None,
            loaded_range: None,
            dirty_timestamps: BTreeSet::new(),
            new_timestamps: BTreeSet::new(),
            deleted_timestamps: BTreeSet::new(),
            version: 1,
            metadata: None,
            storage_initialized: false,
            open_attempted: false,
            initialized: false,
        }
    }
}

impl<R> RecordState<R> {
    /// The state of an object that already holds records (not yet indexed).
    pub fn with_records(records: Vec<Shared<R>>) -> Self {
        Self {
            records,
            ..Self::default()
        }
    }
}

/// The arguments of `key_to_array` that compaction passes.
#[derive(Debug, Clone)]
pub struct ArrayRequest {
    /// `start_datetime`.
    pub start_datetime: DateTime,
    /// `end_datetime`.
    pub end_datetime: DateTime,
    /// `interval`.
    pub interval: Duration,
    /// `fill_method`: `"time"`.
    pub fill_method: &'static str,
    /// `boundary`: `"context"`.
    pub boundary: &'static str,
    /// `align_to_interval`: `True`.
    pub align_to_interval: bool,
}

/// `DatabaseRecordProtocolMixin` over the object of a derived class.
///
/// The required methods give the attributes and the methods of the derived class;
/// the provided methods are the mixin.
pub trait DatabaseRecordProtocol {
    /// The record class.
    type Record: Record;

    /// The state the mixin keeps on the object.
    fn db_state(&self) -> &RecordState<Self::Record>;

    /// The state the mixin keeps on the object.
    fn db_state_mut(&mut self) -> &mut RecordState<Self::Record>;

    /// `self.database`.
    fn database(&self) -> &dyn Storage;

    /// `self.database`.
    fn database_mut(&mut self) -> &mut dyn Storage;

    /// `self.config.database`.
    // WAITING (eos-cache): `ConfigMixin` gives the configuration.
    fn db_config(&self) -> DatabaseConfig;

    /// `self.__class__.__name__`.
    fn class_name(&self) -> String;

    /// `getattr(self, "provider_id", lambda: "unknown")()`.
    fn provider_id(&self) -> String {
        "unknown".to_owned()
    }

    /// `db_namespace()`: the derived class gives it.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` of the mixin.
    fn db_namespace(&self) -> DbResult<String> {
        Err(DbError::new("NotImplementedError", ""))
    }

    /// `record_keys_writable`.
    fn record_keys_writable(&self) -> Vec<String>;

    /// `key_to_array(key, ...)` of the derived class, the elements of the array.
    ///
    /// # Errors
    ///
    /// As the derived class raises them; compaction skips a key on `KeyError`,
    /// `TypeError` and `ValueError`.
    fn key_to_array(&mut self, key: &str, request: &ArrayRequest) -> DbResult<Vec<Value>>;

    /// `db_initial_time_window()`: a hint of derived classes, `None` here.
    fn db_initial_time_window(&self) -> Option<Duration> {
        None
    }

    /// `db_keep_duration()`: `keep_duration_h` of the configuration.
    ///
    /// # Errors
    ///
    /// The errors of `to_duration`.
    fn db_keep_duration(&self) -> DbResult<Option<Duration>> {
        match self.db_config().keep_duration_h {
            None => Ok(None),
            Some(hours) => Ok(Some(duration_of(&Input::Int(hours.saturating_mul(3600)))?)),
        }
    }

    /// `db_compact_tiers()`: 15 minutes after 2 hours, 1 hour after 14 days.
    ///
    /// # Errors
    ///
    /// The errors of `to_duration`.
    fn db_compact_tiers(&self) -> DbResult<Vec<(Duration, Duration)>> {
        Ok(vec![
            (duration_text("2 hours")?, duration_text("15 minutes")?),
            (duration_text("14 days")?, duration_text("1 hour")?),
        ])
    }

    // -----------------------------------------------------------------------------
    // Initialization
    // -----------------------------------------------------------------------------

    /// `_db_init_metadata()`.
    ///
    /// # Errors
    ///
    /// The errors of `_db_save_metadata`.
    fn db_init_metadata(&mut self) -> DbResult<()> {
        let created =
            match to_datetime(&Input::None, &Input::Bool(true), &Input::None, false, false)? {
                Formatted::Text(text) => text,
                Formatted::Value(dt) => dt.str()?,
            };
        let metadata = Value::dict(vec![
            (
                Value::interned("version"),
                Value::int(self.db_state().version),
            ),
            (Value::interned("created"), Value::str(&created)),
            (
                Value::interned("provider_id"),
                Value::interned(&self.provider_id()),
            ),
            (
                Value::interned("compression"),
                Value::Bool(self.database().compression()),
            ),
            (
                Value::interned("backend"),
                Value::interned(&self.database().class_name()),
            ),
        ]);
        self.db_state_mut().metadata = Some(metadata.clone());
        self.db_save_metadata(&metadata)
    }

    /// `_db_ensure_initialized()`: idempotent.
    ///
    /// # Errors
    ///
    /// The errors of `db_namespace` and of the metadata.
    fn db_ensure_initialized(&mut self) -> DbResult<()> {
        if !self.db_state().initialized {
            let state = self.db_state_mut();
            state.record_index = HashMap::new();
            state.sorted_timestamps = Vec::new();
            state.load_phase = LoadPhase::None;
            state.loaded_range = None;
            state.dirty_timestamps = BTreeSet::new();
            state.new_timestamps = BTreeSet::new();
            state.deleted_timestamps = BTreeSet::new();
            state.version = 1;
            state.metadata = None;
            state.storage_initialized = false;
            state.open_attempted = false;
            state.initialized = true;
        }
        let provider = self.db_config().provider;
        if !matches!(provider.as_deref(), None | Some("NoDB"))
            && !self.database().is_open()
            && !self.db_state().open_attempted
        {
            self.db_state_mut().open_attempted = true;
            // An exception of the open is logged; the log message calls
            // `db_namespace()` again, so its exception goes on.
            let namespace = self.db_namespace()?;
            match self.database_mut().open(Some(&namespace)) {
                Ok(()) => {}
                Err(error) if error.unsupported => return Err(error),
                Err(_) => {
                    self.db_namespace()?;
                }
            }
        }
        if !self.db_state().storage_initialized && self.db_enabled() {
            let existing = self.db_load_metadata()?;
            match existing {
                Some(metadata) if truthy(&metadata) => {
                    self.db_state_mut().metadata = Some(metadata);
                }
                _ => self.db_init_metadata()?,
            }
            // The log message.
            self.db_namespace()?;
            self.db_state_mut().storage_initialized = true;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------------

    /// `_db_key_from_timestamp(dt)`.
    fn db_key_from_timestamp(&self, timestamp: &Timestamp) -> Vec<u8> {
        timestamp.key()
    }

    /// `_db_key_to_timestamp(dbkey)`.
    ///
    /// # Errors
    ///
    /// `UnicodeDecodeError` of a key that is no UTF-8.
    fn db_key_to_timestamp(&self, key: &[u8]) -> DbResult<Timestamp> {
        Ok(Timestamp::from_key(key)?)
    }

    /// `_db_timestamp_after(timestamp)`: one second later.
    ///
    /// # Errors
    ///
    /// The errors of `to_datetime`, `add` and `from_datetime`.
    fn db_timestamp_after(&self, timestamp: &Timestamp) -> DbResult<Timestamp> {
        Ok(timestamp.after()?)
    }

    /// `db_previous_timestamp(timestamp, record_filter)`: the largest timestamp before
    /// it, of the records the filter accepts.
    ///
    /// # Errors
    ///
    /// The errors of the database and of the filter.
    fn db_previous_timestamp(
        &mut self,
        timestamp: &Timestamp,
        record_filter: Option<RecordFilter<'_, Self::Record>>,
    ) -> DbResult<Option<Timestamp>> {
        self.db_ensure_initialized()?;
        if let Some(filter) = record_filter {
            self.db_ensure_loaded(None, Some(timestamp), None)?;
            let state = self.db_state();
            let end = bisect_left(&state.sorted_timestamps, timestamp);
            for (ts, record) in state
                .sorted_timestamps
                .iter()
                .zip(&state.records)
                .take(end)
                .rev()
            {
                if filter(&record.borrow())? {
                    return Ok(Some(ts.clone()));
                }
            }
            return Ok(None);
        }
        let sorted = &self.db_state().sorted_timestamps;
        if !sorted.is_empty() {
            let idx = bisect_left(sorted, timestamp);
            if idx > 0 {
                return Ok(Some(sorted[idx - 1].clone()));
            }
        }
        if !self.db_enabled() {
            return Ok(None);
        }
        let namespace = self.db_namespace()?;
        let (db_min_key, _) = self.database_mut().get_key_range(Some(&namespace))?;
        let Some(db_min_key) = db_min_key else {
            return Ok(None);
        };
        let db_min_ts = self.db_key_to_timestamp(&db_min_key)?;
        if timestamp.le(&db_min_ts) {
            return Ok(None);
        }
        let mut end_key = Some(KeyBound::Key(self.db_key_from_timestamp(timestamp)));
        if let Some((loaded_start, _)) = &self.db_state().loaded_range
            && matches!(loaded_start, Timestamp::At(_))
            && timestamp.gt(loaded_start)
        {
            // Only the part that is not loaded yet.
            end_key = Some(KeyBound::Key(loaded_start.key()));
        }
        let namespace = self.db_namespace()?;
        let items =
            self.database_mut()
                .iterate_records(None, end_key.as_ref(), Some(&namespace), false)?;
        let mut previous = None;
        for (key, _) in items {
            let ts = self.db_key_to_timestamp(&key)?;
            if self.db_state().deleted_timestamps.contains(ts.text()) {
                continue;
            }
            previous = Some(ts);
        }
        Ok(previous)
    }

    /// `db_next_timestamp(timestamp, record_filter)`: the smallest timestamp after it, of
    /// the records the filter accepts.
    ///
    /// # Errors
    ///
    /// The errors of the database and of the filter.
    fn db_next_timestamp(
        &mut self,
        timestamp: &Timestamp,
        record_filter: Option<RecordFilter<'_, Self::Record>>,
    ) -> DbResult<Option<Timestamp>> {
        self.db_ensure_initialized()?;
        if let Some(filter) = record_filter {
            self.db_ensure_loaded(Some(timestamp), None, None)?;
            let state = self.db_state();
            let start = bisect_right(&state.sorted_timestamps, timestamp);
            for (ts, record) in state
                .sorted_timestamps
                .iter()
                .zip(&state.records)
                .skip(start)
            {
                if filter(&record.borrow())? {
                    return Ok(Some(ts.clone()));
                }
            }
            return Ok(None);
        }
        let sorted = &self.db_state().sorted_timestamps;
        if !sorted.is_empty() {
            let idx = bisect_right(sorted, timestamp);
            if idx < sorted.len() {
                return Ok(Some(sorted[idx].clone()));
            }
        }
        if !self.db_enabled() {
            return Ok(None);
        }
        let namespace = self.db_namespace()?;
        let (_, db_max_key) = self.database_mut().get_key_range(Some(&namespace))?;
        let Some(db_max_key) = db_max_key else {
            return Ok(None);
        };
        let db_max_ts = self.db_key_to_timestamp(&db_max_key)?;
        if timestamp.ge(&db_max_ts) {
            return Ok(None);
        }
        let timestamp_key = self.db_key_from_timestamp(timestamp);
        let mut start_key = timestamp_key.clone();
        if let Some((_, loaded_end)) = &self.db_state().loaded_range
            && matches!(loaded_end, Timestamp::At(_))
            && timestamp.lt(loaded_end)
        {
            // `max(timestamp, loaded_end)`: the first of equal ones.
            let larger = if loaded_end.gt(timestamp) {
                loaded_end
            } else {
                timestamp
            };
            start_key = larger.key();
        }
        let namespace = self.db_namespace()?;
        let items = self.database_mut().iterate_records(
            Some(&KeyBound::Key(start_key)),
            None,
            Some(&namespace),
            false,
        )?;
        for (key, _) in items {
            if key == timestamp_key {
                continue;
            }
            let ts = self.db_key_to_timestamp(&key)?;
            if self.db_state().deleted_timestamps.contains(ts.text()) {
                continue;
            }
            return Ok(Some(ts));
        }
        Ok(None)
    }

    /// `_db_require_date_time(record)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a record without a date-time.
    fn db_require_date_time(&self, record: &Self::Record) -> DbResult<DateTime> {
        match record.date_time() {
            Some(dt) => Ok(dt),
            None => {
                let namespace = match self.db_namespace() {
                    Ok(namespace) => namespace,
                    Err(error)
                        if error.class_name == "NotImplementedError" && !error.unsupported =>
                    {
                        self.class_name()
                    }
                    Err(error) => return Err(error),
                };
                Err(DbError::value(format!(
                    "Database records require a datetime (namespace='{namespace}', got {})",
                    record.repr()
                )))
            }
        }
    }

    /// `_db_serialize_record(record)`: `pickle.dumps` of `record.model_dump()` with the
    /// date-time in UTC (pickle drops the fold of a local time), then `serialize_data`.
    ///
    /// # Errors
    ///
    /// The errors of the dump, of pickle and of the compression.
    fn db_serialize_record(&self, record: &Self::Record) -> DbResult<Vec<u8>> {
        let dump = record.model_dump()?;
        let utc = self
            .db_require_date_time(record)?
            .in_timezone(&TzArg::Name("UTC".to_owned()))?;
        if let Value::Dict(dict) = &dump {
            let utc = pickle::convert::datetime_value(&utc)?;
            let mut items = dict.items.borrow_mut();
            match items
                .iter_mut()
                .find(|(key, _)| key.as_str() == Some("date_time"))
            {
                Some(slot) => slot.1 = utc,
                None => items.push((Value::interned("date_time"), utc)),
            }
        }
        let data = pickle::dumps(&dump, pickle::HIGHEST_PROTOCOL)?;
        self.database().serialize_data(&data)
    }

    /// `_db_deserialize_record(data)`.
    ///
    /// # Errors
    ///
    /// The errors of the decompression, of pickle and of the record class.
    fn db_deserialize_record(&self, data: &[u8]) -> DbResult<Self::Record> {
        let data = self.database().deserialize_data(data)?;
        let record_data = pickle::loads(&data)?;
        Self::Record::from_dump(&record_data)
    }

    /// `_db_record_from_item(timestamp, data)`: the stored record, its time made to match
    /// the timestamp of its key. A local time in the repeated hour of a clock change comes
    /// back one hour early.
    ///
    /// # Errors
    ///
    /// The errors of `_db_deserialize_record` and of the timestamps.
    fn db_record_from_item(&self, timestamp: &Timestamp, data: &[u8]) -> DbResult<Self::Record> {
        let mut record = self.db_deserialize_record(data)?;
        let date_time = self.db_require_date_time(&record)?;
        if Timestamp::from_datetime(Some(&date_time))? != *timestamp {
            let exact = timestamp.to_datetime()?.add(&Units {
                microseconds: Num::Int(i64::from(date_time.n.microsecond)),
                ..Units::default()
            })?;
            record.set_date_time(datetime_of(&Input::DateTime(exact))?)?;
        }
        Ok(record)
    }

    /// `_db_save_metadata(metadata)`: `pickle.dumps` with the default protocol.
    ///
    /// # Errors
    ///
    /// The errors of `db_namespace`, pickle and the database.
    fn db_save_metadata(&mut self, metadata: &Value) -> DbResult<()> {
        if !self.db_enabled() {
            return Ok(());
        }
        let value = pickle::dumps(metadata, pickle::DEFAULT_PROTOCOL)?;
        let namespace = self.db_namespace()?;
        self.database_mut()
            .set_metadata(Some(&value), Some(&namespace))
    }

    /// `_db_load_metadata()`: `None` for any exception.
    ///
    /// # Errors
    ///
    /// None in Python; a refusal of the port goes on.
    fn db_load_metadata(&mut self) -> DbResult<Option<Value>> {
        if !self.db_enabled() {
            return Ok(None);
        }
        let loaded = (|| -> DbResult<Value> {
            let namespace = self.db_namespace()?;
            match self.database_mut().get_metadata(Some(&namespace))? {
                Some(value) => Ok(pickle::loads(&value)?),
                None => Err(DbError::new(
                    "TypeError",
                    "a bytes-like object is required, not 'NoneType'",
                )),
            }
        })();
        match loaded {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.unsupported => Err(error),
            Err(_) => Ok(None),
        }
    }

    /// `_db_reset_state()`.
    fn db_reset_state(&mut self) {
        let state = self.db_state_mut();
        state.records = Vec::new();
        state.loaded_range = None;
        state.load_phase = LoadPhase::None;
        state.initialized = false;
    }

    /// `_search_window(center_timestamp, time_window)`: `(start, end)` around the
    /// center (now if `None`), the sentinels for an unbounded window.
    ///
    /// # Errors
    ///
    /// `TypeError` of a sentinel center, `ValueError` of a negative window.
    fn search_window(
        &self,
        center_timestamp: Option<&Timestamp>,
        time_window: &TimeWindow,
    ) -> DbResult<(Timestamp, Timestamp)> {
        let window = match time_window {
            TimeWindow::None | TimeWindow::Unbound => {
                return Ok((Timestamp::Start, Timestamp::End));
            }
            TimeWindow::Duration(window) => window,
        };
        if center_timestamp.is_some_and(Timestamp::is_unbound) {
            return Err(DbError::new(
                "TypeError",
                "center_timestamp cannot be of unbounded timestamp type.",
            ));
        }
        let center = match center_timestamp {
            None => now_utc()?,
            Some(center) => center.to_datetime()?,
        };
        let duration = duration_of(&Input::Duration((**window).clone()))?;
        if duration.total_seconds() < 0.0 {
            return Err(DbError::value("time_window must be non-negative"));
        }
        let half = duration.truediv(Num::Int(2))?;
        let start = center.minus_duration(&half)?;
        let end = center.plus_duration(&half)?;
        Ok((
            Timestamp::from_datetime(Some(&start))?,
            Timestamp::from_datetime(Some(&end))?,
        ))
    }

    /// `_db_range_covered(start, end)`: whether the loaded range holds
    /// `[start, end)`.
    fn db_range_covered(&self, start_timestamp: &Timestamp, end_timestamp: &Timestamp) -> bool {
        match &self.db_state().loaded_range {
            None => false,
            Some((loaded_start, loaded_end)) => {
                loaded_start.le(start_timestamp) && end_timestamp.le(loaded_end)
            }
        }
    }

    /// `_db_load_initial_window(center_timestamp)`.
    ///
    /// # Errors
    ///
    /// `RuntimeError` outside of phase `NONE`, and the errors of the load.
    fn db_load_initial_window(&mut self, center_timestamp: Option<&Timestamp>) -> DbResult<()> {
        if !self.db_enabled() {
            return Ok(());
        }
        if self.db_state().load_phase != LoadPhase::None {
            return Err(DbError::runtime(
                "_db_load_initial_window() may only be called when load phase is NONE.",
            ));
        }
        let Some(window_h) = self.db_config().initial_load_window_h else {
            self.db_load_full()?;
            return Ok(());
        };
        let window = duration_of(&Input::Int(window_h.saturating_mul(3600)))?;
        let (start, end) =
            self.search_window(center_timestamp, &TimeWindow::Duration(Box::new(window)))?;
        self.db_load_records(Some(&start), Some(&end))?;
        self.db_state_mut().load_phase = LoadPhase::Initial;
        Ok(())
    }

    /// `_db_load_full()`: loads everything, the number of records loaded.
    ///
    /// # Errors
    ///
    /// The errors of the load.
    fn db_load_full(&mut self) -> DbResult<i64> {
        if !self.db_enabled() || self.db_state().load_phase == LoadPhase::Full {
            return Ok(0);
        }
        let loaded = self.db_load_records(None, None)?;
        self.db_state_mut().load_phase = LoadPhase::Full;
        Ok(loaded)
    }

    /// `_extend_boundaries(start, end)`: the nearest stored records outside the range.
    ///
    /// # Errors
    ///
    /// The errors of the database.
    fn extend_boundaries(
        &mut self,
        start_timestamp: &Timestamp,
        end_timestamp: &Timestamp,
    ) -> DbResult<(Timestamp, Timestamp)> {
        let mut new_start = start_timestamp.clone();
        let mut new_end = end_timestamp.clone();
        let first = self.db_state().sorted_timestamps.first().cloned();
        if let Some(first) = first
            && !start_timestamp.is_unbound()
            && start_timestamp.lt(&first)
        {
            let namespace = self.db_namespace()?;
            let items = self.database_mut().iterate_records(
                Some(&KeyBound::Sentinel(Timestamp::Start)),
                Some(&KeyBound::Key(start_timestamp.key())),
                Some(&namespace),
                true,
            )?;
            for (key, _) in items {
                let ts = self.db_key_to_timestamp(&key)?;
                if self.db_state().deleted_timestamps.contains(ts.text()) {
                    continue;
                }
                if ts.lt(start_timestamp) {
                    new_start = ts;
                }
                break;
            }
        }
        let last = self.db_state().sorted_timestamps.last().cloned();
        if let Some(last) = last
            && !end_timestamp.is_unbound()
            && end_timestamp.gt(&last)
        {
            let namespace = self.db_namespace()?;
            let items = self.database_mut().iterate_records(
                Some(&KeyBound::Key(end_timestamp.key())),
                Some(&KeyBound::Sentinel(Timestamp::End)),
                Some(&namespace),
                false,
            )?;
            for (key, _) in items {
                let ts = self.db_key_to_timestamp(&key)?;
                if self.db_state().deleted_timestamps.contains(ts.text()) {
                    continue;
                }
                if ts.ge(end_timestamp) {
                    new_end = ts;
                }
                break;
            }
        }
        Ok((new_start, new_end))
    }

    /// `_db_ensure_loaded(start, end, center_timestamp=...)`: lazy loading in the
    /// phases `NONE`, `INITIAL` and `FULL`.
    ///
    /// # Errors
    ///
    /// The errors of the load.
    fn db_ensure_loaded(
        &mut self,
        start_timestamp: Option<&Timestamp>,
        end_timestamp: Option<&Timestamp>,
        center_timestamp: Option<&Timestamp>,
    ) -> DbResult<()> {
        if !self.db_enabled() {
            return Ok(());
        }
        let start = start_timestamp.cloned().unwrap_or(Timestamp::Start);
        let end = end_timestamp.cloned().unwrap_or(Timestamp::End);
        let state = self.db_state();
        if let (Some(mem_start), Some(mem_end)) = (
            state.sorted_timestamps.first(),
            state.sorted_timestamps.last(),
        ) {
            if !start.is_start() && !end.is_end() && mem_start.lt(&start) && mem_end.ge(&end) {
                return Ok(());
            }
            if state.load_phase == LoadPhase::Full
                && (start.is_start() || mem_start.lt(&start))
                && (end.is_end() || mem_end.ge(&end))
            {
                return Ok(());
            }
        }
        match self.db_state().load_phase {
            LoadPhase::None => {
                if start.is_start() && end.is_end() {
                    self.db_load_initial_window(center_timestamp)?;
                } else {
                    self.db_load_records(Some(&start), Some(&end))?;
                    self.db_state_mut().load_phase = LoadPhase::Initial;
                }
                Ok(())
            }
            LoadPhase::Initial => {
                let Some((current_start, current_end)) = self.db_state().loaded_range.clone()
                else {
                    return Err(DbError::runtime(
                        "_db_loaded_range shall set when load phase is INITIAL",
                    ));
                };
                if self.db_range_covered(&start, &end) {
                    return Ok(());
                }
                if start == Timestamp::Start && end == Timestamp::End {
                    self.db_load_full()?;
                    return Ok(());
                }
                if start.lt(&current_start) {
                    self.db_load_records(Some(&start), Some(&current_start))?;
                }
                if end.gt(&current_end) {
                    self.db_load_records(Some(&current_end), Some(&end))?;
                }
                Ok(())
            }
            LoadPhase::Full => Ok(()),
        }
    }

    // -----------------------------------------------------------------------------
    // Public interface
    // -----------------------------------------------------------------------------

    /// `db_enabled`: `database.is_open`.
    fn db_enabled(&self) -> bool {
        self.database().is_open()
    }

    /// `db_timestamp_range()`: the range of the records in memory and in storage.
    ///
    /// # Errors
    ///
    /// The errors of the database.
    fn db_timestamp_range(&mut self) -> DbResult<(Option<Timestamp>, Option<Timestamp>)> {
        self.db_ensure_initialized()?;
        let sorted = &self.db_state().sorted_timestamps;
        let memory_min = sorted.first().cloned();
        let memory_max = sorted.last().cloned();
        if !self.db_enabled() {
            return Ok((memory_min, memory_max));
        }
        let namespace = self.db_namespace()?;
        let (db_min_key, db_max_key) = self.database_mut().get_key_range(Some(&namespace))?;
        let (Some(db_min_key), Some(db_max_key)) = (db_min_key, db_max_key) else {
            return Ok((memory_min, memory_max));
        };
        let storage_min = self.db_key_to_timestamp(&db_min_key)?;
        let storage_max = self.db_key_to_timestamp(&db_max_key)?;
        let min = match memory_min {
            Some(m) if !m.text().is_empty() && m.lt(&storage_min) => m,
            _ => storage_min,
        };
        let max = match memory_max {
            Some(m) if !m.text().is_empty() && m.gt(&storage_max) => m,
            _ => storage_max,
        };
        Ok((Some(min), Some(max)))
    }

    /// `list(db_generate_timestamps(start, values_count, interval))`: UTC steps of a
    /// fixed number of seconds (one hour by default).
    ///
    /// # Errors
    ///
    /// `ValueError` of a negative count, and the errors of the date-time arithmetic
    /// (also of the step after the last timestamp, which the generator computes).
    fn db_generate_timestamps(
        &self,
        start_timestamp: &Timestamp,
        values_count: i64,
        interval: Option<&Duration>,
    ) -> DbResult<Vec<Timestamp>> {
        if values_count < 0 {
            return Err(DbError::value("values_count must be non-negative"));
        }
        let interval = match interval {
            Some(interval) => interval.clone(),
            None => duration_of(&Input::Int(3600))?,
        };
        let step_seconds = eos_time::datetime::py_int(interval.total_seconds())?;
        let mut current = start_timestamp.to_datetime()?;
        let mut out = Vec::new();
        for _ in 0..values_count {
            out.push(Timestamp::from_datetime(Some(&current))?);
            current = current.add(&Units {
                seconds: Num::Int(step_seconds),
                ..Units::default()
            })?;
        }
        Ok(out)
    }

    /// `db_get_record(target, time_window=..., record_filter=...)`: the record at the
    /// timestamp, else the nearest accepted one within the window.
    ///
    /// # Errors
    ///
    /// The errors of the load and of the filter.
    fn db_get_record(
        &mut self,
        target_timestamp: &Timestamp,
        time_window: &TimeWindow,
        record_filter: Option<RecordFilter<'_, Self::Record>>,
    ) -> DbResult<Option<Shared<Self::Record>>> {
        self.db_ensure_initialized()?;
        let mut record_filter = record_filter;
        let mut accepted = |record: &Shared<Self::Record>| -> DbResult<bool> {
            match record_filter.as_mut() {
                None => Ok(true),
                Some(filter) => filter(&record.borrow()),
            }
        };
        if matches!(time_window, TimeWindow::None) {
            let after = self.db_timestamp_after(target_timestamp)?;
            self.db_ensure_loaded(Some(target_timestamp), Some(&after), Some(target_timestamp))?;
            let record = self
                .db_state()
                .record_index
                .get(target_timestamp.text())
                .cloned();
            return match record {
                Some(record) if accepted(&record)? => Ok(Some(record)),
                _ => Ok(None),
            };
        }
        let (search_start, search_end) = self.search_window(Some(target_timestamp), time_window)?;
        let load_end = if matches!(search_end, Timestamp::At(_)) {
            self.db_timestamp_after(&search_end)?
        } else {
            search_end.clone()
        };
        self.db_ensure_loaded(Some(&search_start), Some(&load_end), Some(target_timestamp))?;
        let record = self
            .db_state()
            .record_index
            .get(target_timestamp.text())
            .cloned();
        if let Some(record) = record
            && accepted(&record)?
        {
            return Ok(Some(record));
        }
        let timestamps = self.db_state().sorted_timestamps.clone();
        let records = self.db_state().records.clone();
        let in_window = |index: i64| -> bool {
            usize::try_from(index)
                .ok()
                .and_then(|i| timestamps.get(i))
                .is_some_and(|ts| search_start.le(ts) && search_end.ge(ts))
        };
        let record_at = |index: i64| -> Option<Shared<Self::Record>> {
            usize::try_from(index)
                .ok()
                .and_then(|i| records.get(i))
                .cloned()
        };
        let mut after =
            i64::try_from(bisect_left(&timestamps, target_timestamp)).unwrap_or(i64::MAX);
        let mut before = after - 1;
        while in_window(after) {
            match record_at(after) {
                Some(record) if !accepted(&record)? => after += 1,
                Some(_) => break,
                None => return Err(index_error()),
            }
        }
        while in_window(before) {
            match record_at(before) {
                Some(record) if !accepted(&record)? => before -= 1,
                Some(_) => break,
                None => return Err(index_error()),
            }
        }
        let mut candidates = Vec::new();
        for index in [after, before] {
            if in_window(index) {
                candidates.push(record_at(index).ok_or_else(index_error)?);
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        // `min` by the distance to the target: the first of equal distances.
        let mut best: Option<(f64, Shared<Self::Record>)> = None;
        for candidate in candidates {
            let distance = self.distance_seconds(&candidate.borrow(), target_timestamp)?;
            if best.as_ref().is_none_or(|(d, _)| distance < *d) {
                best = Some((distance, candidate));
            }
        }
        let Some((_, record)) = best else {
            return Ok(None);
        };
        if let TimeWindow::Duration(window) = time_window {
            let half_seconds =
                duration_of(&Input::Duration((**window).clone()))?.total_seconds() / 2.0;
            if self.distance_seconds(&record.borrow(), target_timestamp)? > half_seconds {
                return Ok(None);
            }
        }
        Ok(Some(record))
    }

    /// `abs((record.date_time - target.to_datetime()).total_seconds())`.
    ///
    /// # Errors
    ///
    /// The errors of the date-time arithmetic.
    fn distance_seconds(&self, record: &Self::Record, target: &Timestamp) -> DbResult<f64> {
        let dt = self.db_require_date_time(record)?;
        let target = target.to_datetime()?;
        Ok(dt.minus_datetime(&target)?.total_seconds().abs())
    }

    /// `db_insert_record(record, mark_dirty=...)`.
    ///
    /// # Errors
    ///
    /// `ValueError` of a timestamp that is there, and the errors of the load.
    fn db_insert_record(&mut self, record: Shared<Self::Record>, mark_dirty: bool) -> DbResult<()> {
        self.db_ensure_initialized()?;
        let dt = self.db_require_date_time(&record.borrow())?;
        let ts = Timestamp::from_datetime(Some(&dt))?;
        self.db_ensure_loaded(Some(&ts), Some(&ts), None)?;
        if self.db_state().record_index.contains_key(ts.text()) {
            let shown = match record.borrow().date_time() {
                Some(dt) => dt.str()?,
                None => "None".to_owned(),
            };
            return Err(DbError::value(format!(
                "Duplicate timestamp {shown} -> {}",
                ts.text()
            )));
        }
        let state = self.db_state_mut();
        state.deleted_timestamps.remove(ts.text());
        let index = bisect_left(&state.sorted_timestamps, &ts);
        state.sorted_timestamps.insert(index, ts.clone());
        state.records.insert(index, Rc::clone(&record));
        state.record_index.insert(ts.text().to_owned(), record);
        if mark_dirty {
            state.dirty_timestamps.insert(ts.text().to_owned());
            state.new_timestamps.insert(ts.text().to_owned());
        }
        Ok(())
    }

    /// `db_load_records(start, end)`: merges stored records into memory (memory wins),
    /// the number loaded. A record that cannot be read stays in the database, the others
    /// load.
    ///
    /// # Errors
    ///
    /// The errors of the database.
    fn db_load_records(
        &mut self,
        start_timestamp: Option<&Timestamp>,
        end_timestamp: Option<&Timestamp>,
    ) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        if !self.db_enabled() {
            return Ok(0);
        }
        let start = start_timestamp.cloned().unwrap_or(Timestamp::Start);
        let end = end_timestamp.cloned().unwrap_or(Timestamp::End);
        let (query_start, query_end) = self.extend_boundaries(&start, &end)?;
        let start_key = (!query_start.is_unbound()).then(|| KeyBound::Key(query_start.key()));
        let end_key = (!query_end.is_unbound()).then(|| KeyBound::Key(query_end.key()));
        let namespace = self.db_namespace()?;
        let items = self.database_mut().iterate_records(
            start_key.as_ref(),
            end_key.as_ref(),
            Some(&namespace),
            false,
        )?;
        let mut loaded_count = 0;
        for (db_key, value) in items {
            if db_key == DATABASE_METADATA_KEY {
                continue;
            }
            let read = self
                .db_key_to_timestamp(&db_key)
                .and_then(|ts| Ok((self.db_record_from_item(&ts, &value)?, ts)));
            let (record, ts) = match read {
                Ok(read) => read,
                // The log message.
                Err(_) => continue,
            };
            let state = self.db_state_mut();
            if state.deleted_timestamps.contains(ts.text())
                || state.record_index.contains_key(ts.text())
            {
                continue;
            }
            let record = Rc::new(RefCell::new(record));
            let index = bisect_left(&state.sorted_timestamps, &ts);
            state.sorted_timestamps.insert(index, ts.clone());
            state.records.insert(index, Rc::clone(&record));
            state.record_index.insert(ts.text().to_owned(), record);
            loaded_count += 1;
        }
        let state = self.db_state_mut();
        state.loaded_range = Some(match state.loaded_range.take() {
            None => (query_start, query_end),
            Some((mut current_start, mut current_end)) => {
                if query_start.lt(&current_start) {
                    current_start = query_start;
                }
                if query_end.gt(&current_end) {
                    current_end = query_end;
                }
                (current_start, current_end)
            }
        });
        Ok(loaded_count)
    }

    /// `db_delete_records(start, end)`: deletes the records in `[start, end)` from
    /// memory and marks them for deletion in storage, the number deleted.
    ///
    /// # Errors
    ///
    /// The errors of the load.
    fn db_delete_records(
        &mut self,
        start_timestamp: Option<&Timestamp>,
        end_timestamp: Option<&Timestamp>,
    ) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        if start_timestamp.is_none() && end_timestamp.is_none() {
            self.db_load_full()?;
        } else {
            self.db_ensure_loaded(start_timestamp, end_timestamp, None)?;
        }
        let start = start_timestamp.filter(|ts| !ts.text().is_empty());
        let end = end_timestamp.filter(|ts| !ts.text().is_empty());
        let to_delete: Vec<Timestamp> = self
            .db_state()
            .sorted_timestamps
            .iter()
            .filter(|dt| !start.is_some_and(|start| dt.lt(start)))
            .filter(|dt| !end.is_some_and(|end| dt.ge(end)))
            .cloned()
            .collect();
        let state = self.db_state_mut();
        // By identity and at once.
        let mut removed = HashSet::new();
        for dt in &to_delete {
            if let Some(record) = state.record_index.remove(dt.text()) {
                let idx = bisect_left(&state.sorted_timestamps, dt);
                if idx < state.sorted_timestamps.len()
                    && state.sorted_timestamps[idx].text() == dt.text()
                {
                    state.sorted_timestamps.remove(idx);
                }
                removed.insert(Rc::as_ptr(&record));
            }
            state.deleted_timestamps.insert(dt.text().to_owned());
            state.dirty_timestamps.remove(dt.text());
            state.new_timestamps.remove(dt.text());
        }
        if !removed.is_empty() {
            state
                .records
                .retain(|record| !removed.contains(&Rc::as_ptr(record)));
        }
        Ok(i64::try_from(to_delete.len()).unwrap_or(i64::MAX))
    }

    /// `[r async for r in db_iterate_records(start, end)]`.
    ///
    /// # Errors
    ///
    /// The errors of the load and of the records (Python yields the records before the
    /// failing one first).
    fn db_iterate_records(
        &mut self,
        start_timestamp: Option<&Timestamp>,
        end_timestamp: Option<&Timestamp>,
    ) -> DbResult<Vec<Shared<Self::Record>>> {
        self.db_ensure_initialized()?;
        self.db_ensure_loaded(start_timestamp, end_timestamp, None)?;
        let start = start_timestamp.filter(|ts| !ts.text().is_empty());
        let end = end_timestamp.filter(|ts| !ts.text().is_empty());
        let mut start_idx = 0;
        if let Some(start) = start
            && !start.is_unbound()
        {
            start_idx = bisect_left(&self.db_state().sorted_timestamps, start);
        }
        let state = self.db_state();
        let records = state.records.get(start_idx..).unwrap_or_default().to_vec();
        let mut timestamps = state
            .sorted_timestamps
            .get(start_idx..)
            .unwrap_or_default()
            .to_vec();
        // Records that were assigned directly are not indexed.
        if timestamps.len() != records.len() {
            timestamps.clear();
            for record in &records {
                let dt = self.db_require_date_time(&record.borrow())?;
                timestamps.push(Timestamp::from_datetime(Some(&dt))?);
            }
        }
        let mut out = Vec::new();
        for (ts, record) in timestamps.into_iter().zip(records) {
            if start.is_some_and(|start| ts.lt(start)) {
                continue;
            }
            if end.is_some_and(|end| ts.ge(end)) {
                break;
            }
            if self.db_state().deleted_timestamps.contains(ts.text()) {
                continue;
            }
            out.push(record);
        }
        Ok(out)
    }

    /// `db_mark_dirty_record(record)`.
    ///
    /// # Errors
    ///
    /// The errors of the timestamp of the record.
    fn db_mark_dirty_record(&mut self, record: &Self::Record) -> DbResult<()> {
        self.db_ensure_initialized()?;
        let dt = self.db_require_date_time(record)?;
        let ts = Timestamp::from_datetime(Some(&dt))?;
        self.db_state_mut()
            .dirty_timestamps
            .insert(ts.text().to_owned());
        Ok(())
    }

    /// `db_save_records()`: saves the dirty records and deletes the deleted ones, the
    /// number of both. Records the database fails to write stay pending.
    ///
    /// # Errors
    ///
    /// `RuntimeError` of a record whose date-time changed after it was inserted, and
    /// the errors of the database.
    fn db_save_records(&mut self) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        if !self.db_enabled() {
            return Ok(0);
        }
        if self.db_state().dirty_timestamps.is_empty()
            && self.db_state().deleted_timestamps.is_empty()
        {
            return Ok(0);
        }
        let namespace = self.db_namespace()?;
        let mut save_items = Vec::new();
        let dirty: Vec<String> = self.db_state().dirty_timestamps.iter().cloned().collect();
        for dt in dirty {
            let Some(record) = self.db_state().record_index.get(&dt).cloned() else {
                continue;
            };
            let record = record.borrow();
            let current = self.db_require_date_time(&record)?;
            let current_ts = Timestamp::from_datetime(Some(&current))?;
            if current_ts.text() != dt {
                return Err(DbError::runtime(format!(
                    "Record date_time was mutated after insertion (index key {} != current {}); \
                     use delete_by_datetime()+insert_by_datetime() to re-time a record.",
                    Timestamp::At(dt.clone()).repr(),
                    current_ts.repr()
                )));
            }
            let key = dt.as_bytes().to_vec();
            let value = self.db_serialize_record(&record)?;
            save_items.push((key, value));
        }
        let saved_count = i64::try_from(save_items.len()).unwrap_or(i64::MAX);
        let state = self.db_state_mut();
        let mut dirty = std::mem::take(&mut state.dirty_timestamps);
        let mut new = std::mem::take(&mut state.new_timestamps);
        if saved_count > 0
            && let Err(error) = self
                .database_mut()
                .save_records(&save_items, Some(&namespace))
        {
            let state = self.db_state_mut();
            dirty.retain(|ts| state.record_index.contains_key(ts));
            new.retain(|ts| state.record_index.contains_key(ts));
            state.dirty_timestamps.append(&mut dirty);
            state.new_timestamps.append(&mut new);
            return Err(error);
        }
        if !self.db_state().deleted_timestamps.is_empty() {
            let delete_keys: Vec<Vec<u8>> = self
                .db_state()
                .deleted_timestamps
                .iter()
                .map(|dt| dt.as_bytes().to_vec())
                .collect();
            self.database_mut()
                .delete_records(&delete_keys, Some(&namespace))?;
        }
        let state = self.db_state_mut();
        let deleted_count = i64::try_from(state.deleted_timestamps.len()).unwrap_or(i64::MAX);
        state.deleted_timestamps.clear();
        Ok(saved_count + deleted_count)
    }

    /// `db_vacuum(keep_hours, keep_timestamp)`: deletes the records before the cutoff,
    /// the number deleted. The hours count from the newest record, at most from now; of
    /// two limits the later cutoff holds.
    ///
    /// # Errors
    ///
    /// The errors of the deletion and of the save.
    fn db_vacuum(
        &mut self,
        keep_hours: Option<i64>,
        keep_timestamp: Option<&Timestamp>,
    ) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        let mut keep_hours = keep_hours;
        if keep_hours.is_none() && keep_timestamp.is_none() {
            let Some(keep_duration) = self.db_keep_duration()? else {
                // The log message.
                self.db_namespace()?;
                return Ok(0);
            };
            let hours = (keep_duration.total_seconds() / 3600.0).floor();
            keep_hours = Some(eos_time::datetime::py_int(hours)?);
        }
        let mut cutoff = keep_timestamp.cloned();
        if let Some(keep_hours) = keep_hours {
            let (_, db_max) = self.db_timestamp_range()?;
            let Some(db_max) = db_max.filter(|ts| !ts.is_unbound()) else {
                return Ok(0);
            };
            if keep_hours <= 0 {
                cutoff = Some(Timestamp::End);
            } else {
                let earlier = newest_or_now(&db_max)?.subtract(&Units {
                    hours: Num::Int(keep_hours),
                    ..Units::default()
                })?;
                let hours_cutoff = Timestamp::from_datetime(Some(&earlier))?;
                if cutoff.as_ref().is_none_or(|ts| hours_cutoff.gt(ts)) {
                    cutoff = Some(hours_cutoff);
                }
            }
        }
        let deleted_count = self.db_delete_records(None, cutoff.as_ref())?;
        self.db_save_records()?;
        // The log message.
        self.db_namespace()?;
        Ok(deleted_count)
    }

    /// `db_count_records()`: memory, plus storage while not fully loaded.
    ///
    /// # Errors
    ///
    /// The errors of the database.
    fn db_count_records(&mut self) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        let in_memory = i64::try_from(self.db_state().records.len()).unwrap_or(i64::MAX);
        if !self.db_enabled() || self.db_state().load_phase == LoadPhase::Full {
            return Ok(in_memory);
        }
        let namespace = self.db_namespace()?;
        let storage_count = self
            .database_mut()
            .count_records(None, None, Some(&namespace))?;
        let state = self.db_state();
        let pending_deletes = i64::try_from(state.deleted_timestamps.len()).unwrap_or(i64::MAX);
        let new_count = i64::try_from(state.new_timestamps.len()).unwrap_or(i64::MAX);
        Ok(storage_count + new_count - pending_deletes)
    }

    /// `db_get_stats()`.
    ///
    /// # Errors
    ///
    /// The errors of the database.
    fn db_get_stats(&mut self) -> DbResult<Stats> {
        if !self.db_enabled() {
            return Ok(vec![("enabled".to_owned(), Stat::Bool(false))]);
        }
        let namespace = self.db_namespace()?;
        let total_records = self
            .database_mut()
            .count_records(None, None, Some(&namespace))?;
        let config = self.db_config();
        let mut stats = vec![
            ("enabled".to_owned(), Stat::Bool(true)),
            (
                "backend".to_owned(),
                Stat::str(self.database().class_name()),
            ),
            ("path".to_owned(), Stat::str(self.database().storage_path())),
            (
                "memory_records".to_owned(),
                Stat::Int(i64::try_from(self.db_state().records.len()).unwrap_or(i64::MAX)),
            ),
            (
                "compression_enabled".to_owned(),
                Stat::Bool(self.database().compression()),
            ),
            (
                "keep_duration_h".to_owned(),
                Stat::opt_int(config.keep_duration_h),
            ),
            (
                "autosave_interval_sec".to_owned(),
                Stat::opt_int(config.autosave_interval_sec),
            ),
            ("total_records".to_owned(), Stat::Int(total_records)),
        ];
        let backend_stats = self.database_mut().get_backend_stats(Some(&namespace))?;
        update_stats(&mut stats, backend_stats);
        let (min, max) = self.db_timestamp_range()?;
        let text =
            |ts: Option<Timestamp>| ts.map_or_else(|| "None".to_owned(), |ts| ts.text().to_owned());
        update_stats(
            &mut stats,
            vec![(
                "timestamp_range".to_owned(),
                Stat::Map(vec![
                    ("min".to_owned(), Stat::Str(text(min))),
                    ("max".to_owned(), Stat::Str(text(max))),
                ]),
            )],
        );
        Ok(stats)
    }

    // -----------------------------------------------------------------------------
    // Tiered compaction
    // -----------------------------------------------------------------------------

    /// `_db_get_compact_state(tier_interval)`: the last cutoff of the tier.
    ///
    /// # Errors
    ///
    /// `AttributeError` of metadata that is no dict.
    fn db_get_compact_state(&self, tier_interval: &Duration) -> DbResult<Option<Timestamp>> {
        let Some(metadata) = &self.db_state().metadata else {
            return Ok(None);
        };
        let key = compact_key(tier_interval)?;
        let Value::Dict(dict) = metadata else {
            return Err(DbError::new(
                "AttributeError",
                format!("'{}' object has no attribute 'get'", metadata.type_name()),
            ));
        };
        let items = dict.items.borrow();
        let found = items
            .iter()
            .find(|(k, _)| k.as_str() == Some(key.as_str()))
            .map(|(_, v)| v.clone());
        match found {
            None => Ok(None),
            Some(value) if !truthy(&value) => Ok(None),
            Some(Value::Str(text)) => Ok(Some(Timestamp::At(text.text.clone()))),
            Some(other) => Err(DbError::unsupported(format!(
                "a compaction cutoff of type {} in the metadata",
                other.type_name()
            ))),
        }
    }

    /// `_db_set_compact_state(tier_interval, cutoff_ts)`.
    ///
    /// # Errors
    ///
    /// The errors of `_db_save_metadata`.
    fn db_set_compact_state(
        &mut self,
        tier_interval: &Duration,
        cutoff: &Timestamp,
    ) -> DbResult<()> {
        let key = compact_key(tier_interval)?;
        let metadata = self
            .db_state_mut()
            .metadata
            .get_or_insert_with(|| Value::dict(Vec::new()))
            .clone();
        let Value::Dict(dict) = &metadata else {
            return Err(DbError::unsupported(
                "item assignment to metadata that is no dict",
            ));
        };
        {
            let mut items = dict.items.borrow_mut();
            let value = Value::str(cutoff.text());
            match items
                .iter_mut()
                .find(|(k, _)| k.as_str() == Some(key.as_str()))
            {
                Some(slot) => slot.1 = value,
                None => items.push((Value::str(&key), value)),
            }
        }
        self.db_save_metadata(&metadata)
    }

    /// `_db_compact_tier(age_threshold, target_interval)`: downsamples the records
    /// older than the threshold before the newest record or now, the number of original
    /// records deleted.
    ///
    /// # Errors
    ///
    /// The errors of the load, the records, `key_to_array` (other than `KeyError`,
    /// `TypeError` and `ValueError`) and the database.
    #[allow(clippy::too_many_lines)]
    fn db_compact_tier(
        &mut self,
        age_threshold: &Duration,
        target_interval: &Duration,
    ) -> DbResult<i64> {
        self.db_ensure_initialized()?;
        let interval_sec = eos_time::datetime::py_int(target_interval.total_seconds())?;
        if interval_sec <= 0 {
            return Ok(0);
        }
        let (_, db_max) = self.db_timestamp_range()?;
        let Some(db_max) = db_max.filter(|ts| !ts.is_unbound()) else {
            return Ok(0);
        };
        let newest_dt = newest_or_now(&db_max)?;
        let raw_cutoff_dt = newest_dt.minus_duration(age_threshold)?;
        let raw_cutoff_epoch = eos_time::datetime::py_int(raw_cutoff_dt.timestamp()?)?;
        let floored_cutoff_epoch = floor_div(raw_cutoff_epoch, interval_sec)? * interval_sec;
        let new_cutoff_dt = from_epoch(floored_cutoff_epoch)?;
        let new_cutoff_ts = Timestamp::from_datetime(Some(&new_cutoff_dt))?;

        let last_cutoff_ts = self.db_get_compact_state(target_interval)?;
        if let Some(last) = &last_cutoff_ts
            && last.ge(&new_cutoff_ts)
        {
            // The log message.
            self.db_namespace()?;
            return Ok(0);
        }
        let (db_min, _) = self.db_timestamp_range()?;
        let Some(db_min) = db_min.filter(|ts| !ts.is_unbound()) else {
            return Ok(0);
        };
        let raw_window_start_ts = last_cutoff_ts.unwrap_or(db_min);
        if raw_window_start_ts.ge(&new_cutoff_ts) {
            return Ok(0);
        }
        let raw_window_start_dt = raw_window_start_ts.to_datetime()?;
        let raw_start_epoch = eos_time::datetime::py_int(raw_window_start_dt.timestamp()?)?;
        let floored_start_epoch = floor_div(raw_start_epoch, interval_sec)? * interval_sec;
        let window_start_dt = from_epoch(floored_start_epoch)?;
        let window_start_ts = Timestamp::from_datetime(Some(&window_start_dt))?;
        let window_end_dt = new_cutoff_dt;
        let window_end_ts = new_cutoff_ts.clone();

        self.db_ensure_loaded(Some(&window_start_ts), Some(&window_end_ts), None)?;
        let namespace = self.db_namespace()?;
        let existing_count = self.database_mut().count_records(
            Some(&KeyBound::Key(window_start_ts.key())),
            Some(&KeyBound::Key(window_end_ts.key())),
            Some(&namespace),
        )?;
        let window_sec = eos_time::datetime::py_int(
            window_end_dt
                .minus_datetime(&window_start_dt)?
                .total_seconds(),
        )?;
        let resampled_count = floor_div(window_sec + interval_sec - 1, interval_sec)?;
        if existing_count == 0 {
            self.db_set_compact_state(target_interval, &new_cutoff_ts)?;
            return Ok(0);
        }

        if existing_count <= resampled_count {
            let mut records_in_window = Vec::new();
            for record in self.db_state().records.clone() {
                let dt = self.db_require_date_time(&record.borrow())?;
                if window_start_dt.py_cmp(&dt)?.is_le() && dt.py_cmp(&window_end_dt)?.is_lt() {
                    records_in_window.push(record);
                }
            }
            let mut misaligned = false;
            for record in &records_in_window {
                let epoch = record_epoch(&*record.borrow())?;
                if modulo(epoch, interval_sec)? != 0 {
                    misaligned = true;
                }
            }
            // The log messages.
            if !misaligned {
                self.db_namespace()?;
                window_start_dt.str()?;
                self.db_set_compact_state(target_interval, &new_cutoff_ts)?;
                return Ok(0);
            }
            self.db_namespace()?;

            let sorted = sort_by_date_time(records_in_window)?;
            let writable = self.record_keys_writable();
            let mut snapped_bucket: Vec<(i64, Vec<(String, Value)>)> = Vec::new();
            for record in &sorted {
                let record = record.borrow();
                let snapped_epoch =
                    floor_div(record_epoch(&*record)?, interval_sec)? * interval_sec;
                let position = match snapped_bucket.iter().position(|(e, _)| *e == snapped_epoch) {
                    Some(position) => position,
                    None => {
                        snapped_bucket.push((snapped_epoch, Vec::new()));
                        snapped_bucket.len() - 1
                    }
                };
                for key in &writable {
                    if key == "date_time" {
                        continue;
                    }
                    let value = match record.get_item(key) {
                        Ok(value) => value,
                        Err(error) if error.class_name == "KeyError" => continue,
                        Err(error) => return Err(error),
                    };
                    let bucket = &mut snapped_bucket[position].1;
                    let slot = bucket.iter().position(|(k, _)| k == key);
                    let empty = slot.is_none_or(|i| matches!(bucket[i].1, Value::None));
                    if !matches!(value, Value::None) && empty {
                        match slot {
                            Some(i) => bucket[i].1 = value,
                            None => bucket.push((key.clone(), value)),
                        }
                    }
                }
            }
            let deleted = self.db_delete_records(Some(&window_start_ts), Some(&window_end_ts))?;
            for (snapped_epoch, values) in &snapped_bucket {
                if values.is_empty() {
                    continue;
                }
                let snapped_dt = from_epoch(*snapped_epoch)?;
                let record = Self::Record::from_fields(snapped_dt, values)?;
                self.db_insert_record(Rc::new(RefCell::new(record)), true)?;
            }
            self.db_save_records()?;
            self.db_set_compact_state(target_interval, &new_cutoff_ts)?;
            // The log message.
            self.db_namespace()?;
            window_start_dt.str()?;
            window_end_dt.str()?;
            return Ok(deleted);
        }

        let request = ArrayRequest {
            start_datetime: window_start_dt.clone(),
            end_datetime: window_end_dt.clone(),
            interval: target_interval.clone(),
            fill_method: "time",
            boundary: "context",
            align_to_interval: true,
        };
        let mut compacted_data: Vec<(String, Vec<Value>)> = Vec::new();
        let mut compacted_timestamps: Vec<DateTime> = Vec::new();
        for key in self.record_keys_writable() {
            if key == "date_time" {
                continue;
            }
            let array = match self.key_to_array(&key, &request) {
                Ok(array) => array,
                Err(error)
                    if matches!(error.class_name, "KeyError" | "TypeError" | "ValueError") =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if array.is_empty() {
                continue;
            }
            if compacted_timestamps.is_empty() {
                let start_epoch = eos_time::datetime::py_int(window_start_dt.timestamp()?)?;
                let mut first_bucket_epoch = floor_div(start_epoch, interval_sec)? * interval_sec;
                while first_bucket_epoch < start_epoch {
                    first_bucket_epoch += interval_sec;
                }
                for i in 0..array.len() {
                    let i = i64::try_from(i).unwrap_or(i64::MAX);
                    compacted_timestamps.push(from_epoch(first_bucket_epoch + i * interval_sec)?);
                }
            }
            if array.len() == compacted_timestamps.len() {
                match compacted_data.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = array,
                    None => compacted_data.push((key, array)),
                }
            }
        }
        if compacted_data.is_empty() || compacted_timestamps.is_empty() {
            self.db_set_compact_state(target_interval, &new_cutoff_ts)?;
            return Ok(0);
        }
        let deleted = self.db_delete_records(Some(&window_start_ts), Some(&window_end_ts))?;
        for (i, dt) in compacted_timestamps.iter().enumerate() {
            let values: Vec<(String, Value)> = compacted_data
                .iter()
                .filter_map(|(key, array)| {
                    array
                        .get(i)
                        .filter(|value| !matches!(value, Value::None))
                        .map(|value| (key.clone(), value.clone()))
                })
                .collect();
            if !values.is_empty() {
                let record = Self::Record::from_fields(dt.clone(), &values)?;
                self.db_insert_record(Rc::new(RefCell::new(record)), true)?;
            }
        }
        self.db_save_records()?;
        self.db_set_compact_state(target_interval, &new_cutoff_ts)?;
        // The log message.
        self.db_namespace()?;
        window_start_dt.str()?;
        window_end_dt.str()?;
        Ok(deleted)
    }

    /// `db_compact(compact_tiers)`: the tiers coarsest first, the number of original
    /// records deleted.
    ///
    /// # Errors
    ///
    /// The errors of the tiers.
    fn db_compact(&mut self, compact_tiers: Option<Vec<(Duration, Duration)>>) -> DbResult<i64> {
        let tiers = match compact_tiers {
            Some(tiers) => tiers,
            None => self.db_compact_tiers()?,
        };
        let mut total_deleted = 0;
        for (age_threshold, target_interval) in tiers.iter().rev() {
            total_deleted += self.db_compact_tier(age_threshold, target_interval)?;
        }
        Ok(total_deleted)
    }
}

/// A `record_filter` of `db_get_record`.
pub type RecordFilter<'a, R> = &'a mut dyn FnMut(&R) -> DbResult<bool>;

/// Python's `a // b` of ints.
fn floor_div(a: i64, b: i64) -> DbResult<i64> {
    eos_numeric::py::floor_div_int(a, b)
        .map_err(|error| DbError::new("ZeroDivisionError", error.to_string()))
}

/// Python's `a % b` of ints.
fn modulo(a: i64, b: i64) -> DbResult<i64> {
    eos_numeric::py::modulo_int(a, b)
        .map_err(|error| DbError::new("ZeroDivisionError", error.to_string()))
}

/// `IndexError` of `records[index]` beside a shorter `records` list.
fn index_error() -> DbError {
    DbError::new("IndexError", "list index out of range")
}

/// The `bool()` of a value.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(i) => !matches!(i, pickle::PyInt::Small(0)),
        Value::Float(f) => *f != 0.0,
        Value::Float64(f) => **f != 0.0,
        Value::Str(s) => !s.text.is_empty(),
        Value::Bytes(b) => !b.is_empty(),
        Value::Tuple(t) => !t.items.is_empty(),
        Value::List(l) => !l.items.borrow().is_empty(),
        Value::Dict(d) => !d.items.borrow().is_empty(),
        _ => true,
    }
}

/// `f"last_compact_cutoff_{int(tier_interval.total_seconds())}"`.
fn compact_key(tier_interval: &Duration) -> DbResult<String> {
    let seconds = eos_time::datetime::py_int(tier_interval.total_seconds())?;
    Ok(format!("last_compact_cutoff_{seconds}"))
}

/// `DateTime.fromtimestamp(epoch, tz=UTC)` of the `DateTime` of `datetimeutil` (the
/// pydantic class): `instance(datetime.fromtimestamp(epoch, tz=UTC), tz=UTC)`.
fn from_epoch(epoch: i64) -> DbResult<DateTime> {
    let n = eos_time::datetime::utc_from_timestamp(Num::Int(epoch))?;
    Ok(DateTime::create(
        n.year,
        i64::from(n.month),
        i64::from(n.day),
        i64::from(n.hour),
        i64::from(n.minute),
        i64::from(n.second),
        i64::from(n.microsecond),
        Some(&TzArg::Tz(tz::utc())),
        0,
        false,
        eos_time::datetime::DtClass::Pydantic,
    )?)
}

/// `int(record.date_time.timestamp())`.
fn record_epoch<R: Record>(record: &R) -> DbResult<i64> {
    match record.date_time() {
        Some(dt) => Ok(eos_time::datetime::py_int(dt.timestamp()?)?),
        None => Err(DbError::new(
            "AttributeError",
            "'NoneType' object has no attribute 'timestamp'",
        )),
    }
}

/// `sorted(records, key=lambda r: r.date_time)`: stable, by `<` of the date-times.
fn sort_by_date_time<R: Record>(records: Vec<Shared<R>>) -> DbResult<Vec<Shared<R>>> {
    let mut keyed = Vec::with_capacity(records.len());
    for record in records {
        let dt = record.borrow().date_time();
        keyed.push((dt, record));
    }
    // Insertion sort by `<`, so that a failing comparison raises as in Python.
    let mut out: Vec<(Option<DateTime>, Shared<R>)> = Vec::with_capacity(keyed.len());
    for (dt, record) in keyed {
        let mut position = out.len();
        while position > 0 {
            let less = match (&dt, &out[position - 1].0) {
                (Some(a), Some(b)) => a.py_cmp(b)?.is_lt(),
                _ => {
                    return Err(DbError::new(
                        "TypeError",
                        "'<' not supported between instances of 'NoneType' and 'DateTime'",
                    ));
                }
            };
            if !less {
                break;
            }
            position -= 1;
        }
        out.insert(position, (dt, record));
    }
    Ok(out.into_iter().map(|(_, record)| record).collect())
}

/// `to_duration(value)`.
fn duration_of(value: &Input) -> DbResult<Duration> {
    match to_duration(value, &Input::None)? {
        Formatted::Value(duration) => Ok(duration),
        Formatted::Text(_) => Err(DbError::unsupported("to_duration returned text")),
    }
}

/// `to_duration(text)`.
fn duration_text(text: &str) -> DbResult<Duration> {
    duration_of(&Input::Str(text.to_owned()))
}

/// `to_datetime(value)`.
fn datetime_of(value: &Input) -> DbResult<DateTime> {
    match to_datetime(value, &Input::None, &Input::None, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DbError::unsupported("to_datetime returned text")),
    }
}

/// `to_datetime().in_timezone("UTC")`.
fn now_utc() -> DbResult<DateTime> {
    Ok(datetime_of(&Input::None)?.in_timezone(&TzArg::Name("UTC".to_owned()))?)
}

/// `min(db_max.to_datetime(), now)`: a record of the future does not make others old.
fn newest_or_now(db_max: &Timestamp) -> DbResult<DateTime> {
    let newest = db_max.to_datetime()?;
    let now = now_utc()?;
    Ok(if now.py_cmp(&newest)?.is_lt() {
        now
    } else {
        newest
    })
}
