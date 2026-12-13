//! Replays the golden cases of `parity/targets/databaserecords.py`: scripts of
//! operations of the record mixin over a database in memory, compared step by step with
//! the result, the state of the mixin, the stored data and the calls to the database.

mod common;
mod dates;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use eos_database::backend::{DatabaseConfig, KeyBound, KeyRange, Stat, Stats};
use eos_database::compression;
use eos_database::error::{DbError, DbResult};
use eos_database::pickle::{self, Value, convert};
use eos_database::records::{
    ArrayRequest, DatabaseRecordProtocol, Record, RecordFilter, RecordState, Shared, Storage,
};
use eos_database::timestamp::{Op, TimeWindow, Timestamp};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_time::datetime::DateTime;
use eos_time::duration::Duration;

// ---------------------------------------------------------------- the record

#[derive(Debug, Clone, Copy, PartialEq)]
enum Number {
    Float(f64),
    Float64(f64),
}

impl Number {
    fn of(value: &Value) -> DbResult<Option<Self>> {
        match value {
            Value::None => Ok(None),
            Value::Float(x) => Ok(Some(Self::Float(*x))),
            Value::Float64(x) => Ok(Some(Self::Float64(**x))),
            other => Err(DbError::unsupported(format!(
                "a sample value of type {}",
                other.type_name()
            ))),
        }
    }

    fn get(self) -> f64 {
        match self {
            Self::Float(x) | Self::Float64(x) => x,
        }
    }

    fn value(self) -> Value {
        match self {
            Self::Float(x) => Value::Float(x),
            Self::Float64(x) => Value::Float64(Rc::new(x)),
        }
    }

    fn repr(self) -> String {
        match self {
            Self::Float(x) => eos_numeric::pyfmt::float_repr(x),
            Self::Float64(x) => format!("np.float64({})", eos_numeric::pyfmt::float_repr(x)),
        }
    }
}

#[derive(Debug, Clone)]
struct SampleRecord {
    date_time: Option<DateTime>,
    value: Option<Number>,
}

impl Record for SampleRecord {
    fn date_time(&self) -> Option<DateTime> {
        self.date_time.clone()
    }

    fn model_dump(&self) -> DbResult<Value> {
        let date_time = match &self.date_time {
            None => Value::None,
            Some(dt) => convert::datetime_value(dt)?,
        };
        Ok(Value::dict(vec![
            (Value::interned("date_time"), date_time),
            (
                Value::interned("value"),
                self.value.map_or(Value::None, Number::value),
            ),
        ]))
    }

    fn from_dump(dump: &Value) -> DbResult<Self> {
        let Value::Dict(dict) = dump else {
            return Err(DbError::new(
                "TypeError",
                format!(
                    "parity.targets.databaserecords.SampleRecord() argument after ** must be \
                     a mapping, not {}",
                    dump.type_name()
                ),
            ));
        };
        let mut record = Self {
            date_time: None,
            value: None,
        };
        for (key, value) in dict.items.borrow().iter() {
            match key.as_str() {
                Some("date_time") => {
                    record.date_time = match value {
                        Value::None => None,
                        other => Some(convert::value_datetime(other)?),
                    }
                }
                Some("value") => record.value = Number::of(value)?,
                Some(other) => {
                    return Err(DbError::new(
                        "TypeError",
                        format!(
                            "SampleRecord.__init__() got an unexpected keyword argument '{other}'"
                        ),
                    ));
                }
                None => return Err(DbError::new("TypeError", "keywords must be strings")),
            }
        }
        Ok(record)
    }

    fn from_fields(date_time: DateTime, values: &[(String, Value)]) -> DbResult<Self> {
        let mut record = Self {
            date_time: Some(date_time),
            value: None,
        };
        for (key, value) in values {
            if key != "value" {
                return Err(DbError::unsupported(format!("the field {key}")));
            }
            record.value = Number::of(value)?;
        }
        Ok(record)
    }

    fn get_item(&self, key: &str) -> DbResult<Value> {
        match key {
            "date_time" => match &self.date_time {
                None => Ok(Value::None),
                Some(dt) => Ok(convert::datetime_value(dt)?),
            },
            "value" => Ok(self.value.map_or(Value::None, Number::value)),
            other => Err(DbError::new("KeyError", format!("'{other}'"))),
        }
    }

    fn repr(&self) -> String {
        format!(
            "SampleRecord(date_time={}, value={})",
            self.date_time
                .as_ref()
                .map_or_else(|| "None".to_owned(), DateTime::repr),
            self.value.map_or_else(|| "None".to_owned(), Number::repr)
        )
    }

    fn py_eq(&self, other: &Self) -> bool {
        let same_dt = match (&self.date_time, &other.date_time) {
            (None, None) => true,
            (Some(a), Some(b)) => a.eq(b).unwrap_or(false),
            _ => false,
        };
        let same_value = match (self.value, other.value) {
            (None, None) => true,
            (Some(a), Some(b)) => a.get() == b.get(),
            _ => false,
        };
        same_dt && same_value
    }
}

// ---------------------------------------------------------------- the database

fn ns_node(namespace: Option<&str>) -> Golden {
    namespace.map_or(Golden::Null, |ns| Golden::Str(ns.to_owned()))
}

fn bound_node(bound: Option<&KeyBound>) -> Golden {
    match bound {
        None => Golden::Null,
        Some(KeyBound::Key(key)) => Golden::Bytes(key.clone()),
        Some(KeyBound::Sentinel(ts)) => {
            Golden::map([("sentinel", Golden::Str(ts.text().to_owned()))])
        }
    }
}

fn static_class(name: &str) -> &'static str {
    match name {
        "RuntimeError" => "RuntimeError",
        "OSError" => "OSError",
        _ => "ValueError",
    }
}

type Store = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Default)]
struct MemoryStorage {
    data: BTreeMap<Option<String>, Store>,
    metadata: BTreeMap<Option<String>, Vec<u8>>,
    is_open: bool,
    opens: bool,
    log: Vec<Golden>,
    failures: HashMap<String, (String, String)>,
}

impl MemoryStorage {
    fn call(&mut self, entry: Vec<Golden>) -> DbResult<()> {
        let method = match &entry[0] {
            Golden::Str(name) => name.clone(),
            _ => String::new(),
        };
        self.log.push(Golden::List(entry));
        match self.failures.remove(&method) {
            Some((class, message)) => Err(DbError::new(static_class(&class), message)),
            None => Ok(()),
        }
    }

    fn select(
        &self,
        namespace: Option<&str>,
        start: Option<&KeyBound>,
        end: Option<&KeyBound>,
    ) -> DbResult<Vec<Vec<u8>>> {
        let compare = |key: &[u8], bound: &KeyBound, op: Op| -> DbResult<bool> {
            Ok(match bound {
                KeyBound::Key(other) => match op {
                    Op::Lt => key < other.as_slice(),
                    Op::Ge => key >= other.as_slice(),
                    Op::Le => key <= other.as_slice(),
                    Op::Gt => key > other.as_slice(),
                },
                KeyBound::Sentinel(ts) => Timestamp::bytes_op(key, op, ts)?,
            })
        };
        let mut out = Vec::new();
        if let Some(data) = self.data.get(&namespace.map(str::to_owned)) {
            for key in data.keys() {
                if key.as_slice() == b"__metadata__" {
                    continue;
                }
                if let Some(start) = start
                    && compare(key, start, Op::Lt)?
                {
                    continue;
                }
                if let Some(end) = end
                    && compare(key, end, Op::Ge)?
                {
                    continue;
                }
                out.push(key.clone());
            }
        }
        Ok(out)
    }
}

impl Storage for MemoryStorage {
    fn class_name(&self) -> String {
        "MemoryDatabase".to_owned()
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn compression(&self) -> bool {
        false
    }

    fn storage_path(&self) -> String {
        "/memory/db".to_owned()
    }

    fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        self.call(vec![Golden::Str("open".into()), ns_node(namespace)])?;
        if self.opens {
            self.is_open = true;
        }
        Ok(())
    }

    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()> {
        self.call(vec![
            Golden::Str("set_metadata".into()),
            metadata.map_or(Golden::Null, |m| Golden::Bytes(m.to_vec())),
            ns_node(namespace),
        ])?;
        let key = namespace.map(str::to_owned);
        match metadata {
            None => {
                self.metadata.remove(&key);
            }
            Some(m) => {
                self.metadata.insert(key, m.to_vec());
            }
        }
        Ok(())
    }

    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        self.call(vec![Golden::Str("get_metadata".into()), ns_node(namespace)])?;
        Ok(self.metadata.get(&namespace.map(str::to_owned)).cloned())
    }

    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        let mut sorted = records.to_vec();
        sorted.sort();
        self.call(vec![
            Golden::Str("save_records".into()),
            Golden::List(
                sorted
                    .iter()
                    .map(|(k, v)| {
                        Golden::List(vec![Golden::Bytes(k.clone()), Golden::Bytes(v.clone())])
                    })
                    .collect(),
            ),
            ns_node(namespace),
        ])?;
        let data = self.data.entry(namespace.map(str::to_owned)).or_default();
        for (key, value) in records {
            data.insert(key.clone(), value.clone());
        }
        Ok(i64::try_from(records.len()).unwrap_or(i64::MAX))
    }

    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64> {
        let mut sorted = keys.to_vec();
        sorted.sort();
        self.call(vec![
            Golden::Str("delete_records".into()),
            Golden::List(sorted.into_iter().map(Golden::Bytes).collect()),
            ns_node(namespace),
        ])?;
        let mut deleted = 0;
        if let Some(data) = self.data.get_mut(&namespace.map(str::to_owned)) {
            for key in keys {
                if data.remove(key).is_some() {
                    deleted += 1;
                }
            }
        }
        Ok(deleted)
    }

    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.call(vec![
            Golden::Str("iterate_records".into()),
            bound_node(start_key),
            bound_node(end_key),
            ns_node(namespace),
            Golden::Bool(reverse),
        ])?;
        let mut keys = self.select(namespace, start_key, end_key)?;
        if reverse {
            keys.reverse();
        }
        let data = self.data.get(&namespace.map(str::to_owned));
        Ok(keys
            .into_iter()
            .filter_map(|key| {
                let value = data.and_then(|d| d.get(&key)).cloned()?;
                Some((key, value))
            })
            .collect())
    }

    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        self.call(vec![
            Golden::Str("count_records".into()),
            bound_node(start_key),
            bound_node(end_key),
            ns_node(namespace),
        ])?;
        let keys = self.select(namespace, start_key, end_key)?;
        Ok(i64::try_from(keys.len()).unwrap_or(i64::MAX))
    }

    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange> {
        self.call(vec![
            Golden::Str("get_key_range".into()),
            ns_node(namespace),
        ])?;
        let keys = self.select(namespace, None, None)?;
        Ok((keys.first().cloned(), keys.last().cloned()))
    }

    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        self.call(vec![
            Golden::Str("get_backend_stats".into()),
            ns_node(namespace),
        ])?;
        let records = self.select(namespace, None, None)?.len();
        Ok(vec![
            ("backend".to_owned(), Stat::str("memory")),
            (
                "namespace".to_owned(),
                namespace.map_or(Stat::None, Stat::str),
            ),
            (
                "records".to_owned(),
                Stat::Int(i64::try_from(records).unwrap_or(i64::MAX)),
            ),
        ])
    }

    fn serialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        Ok(data.to_vec())
    }

    fn deserialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        compression::deserialize_data(data)
    }
}

// ---------------------------------------------------------------- the sequence

struct SampleSequence {
    state: RecordState<SampleRecord>,
    storage: MemoryStorage,
    config: DatabaseConfig,
    namespace: Option<String>,
    keys: Vec<String>,
    tiers: Option<Vec<(Duration, Duration)>>,
    arrays: Vec<Golden>,
}

impl DatabaseRecordProtocol for SampleSequence {
    type Record = SampleRecord;

    fn db_state(&self) -> &RecordState<SampleRecord> {
        &self.state
    }

    fn db_state_mut(&mut self) -> &mut RecordState<SampleRecord> {
        &mut self.state
    }

    fn database(&self) -> &dyn Storage {
        &self.storage
    }

    fn database_mut(&mut self) -> &mut dyn Storage {
        &mut self.storage
    }

    fn db_config(&self) -> DatabaseConfig {
        self.config.clone()
    }

    fn class_name(&self) -> String {
        "SampleSequence".to_owned()
    }

    fn db_namespace(&self) -> DbResult<String> {
        self.namespace
            .clone()
            .ok_or_else(|| DbError::new("NotImplementedError", ""))
    }

    fn record_keys_writable(&self) -> Vec<String> {
        self.keys.clone()
    }

    fn db_compact_tiers(&self) -> DbResult<Vec<(Duration, Duration)>> {
        match &self.tiers {
            Some(tiers) => Ok(tiers.clone()),
            None => Ok(vec![
                (text_duration("2 hours")?, text_duration("15 minutes")?),
                (text_duration("14 days")?, text_duration("1 hour")?),
            ]),
        }
    }

    fn key_to_array(&mut self, key: &str, request: &ArrayRequest) -> DbResult<Vec<Value>> {
        self.arrays.push(Golden::List(vec![
            Golden::Str(key.to_owned()),
            dates::encode_datetime(&request.start_datetime)?,
            dates::encode_datetime(&request.end_datetime)?,
            Golden::Float(request.interval.total_seconds()),
            Golden::Str(request.fill_method.to_owned()),
            Golden::Str("mean".to_owned()),
            Golden::Bool(true),
            Golden::Str(request.boundary.to_owned()),
            Golden::Bool(request.align_to_interval),
        ]));
        if key != "value" {
            return Err(DbError::new("KeyError", format!("'{key}'")));
        }
        let int = |x: f64| -> DbResult<i64> { Ok(eos_time::datetime::py_int(x)?) };
        let step = int(request.interval.total_seconds())?;
        let start = int(request.start_datetime.timestamp()?)?;
        let end = int(request.end_datetime.timestamp()?)?;
        let mut bucket = eos_numeric::py::floor_div_int(start, step)
            .map_err(|e| DbError::new("ZeroDivisionError", e.to_string()))?
            * step;
        while bucket < start {
            bucket += step;
        }
        let mut out = Vec::new();
        while bucket < end {
            let mut values = Vec::new();
            for record in &self.state.records {
                let record = record.borrow();
                let (Some(dt), Some(value)) = (&record.date_time, record.value) else {
                    continue;
                };
                let epoch = int(dt.timestamp()?)?;
                if bucket <= epoch && epoch < bucket + step {
                    values.push(value.get());
                }
            }
            if values.is_empty() {
                out.push(Value::None);
            } else {
                let mut total = 0.0;
                for item in &values {
                    total += item;
                }
                #[allow(clippy::cast_precision_loss)]
                out.push(Value::Float64(Rc::new(total / values.len() as f64)));
            }
            bucket += step;
        }
        Ok(out)
    }
}

fn text_duration(text: &str) -> DbResult<Duration> {
    use eos_time::datetimeutil::{Formatted, Input, to_duration};
    match to_duration(&Input::Str(text.to_owned()), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DbError::unsupported("text")),
    }
}

// ---------------------------------------------------------------- descriptions

fn err(message: impl Into<String>) -> Error {
    common::err(message)
}

fn ts_in(desc: &Golden) -> Result<Option<Timestamp>, Error> {
    Ok(match desc {
        Golden::Null => None,
        Golden::Str(s) if s == "UNBOUND_START" => Some(Timestamp::Start),
        Golden::Str(s) if s == "UNBOUND_END" => Some(Timestamp::End),
        Golden::Str(s) => Some(Timestamp::at(s.clone())),
        other => return Err(err(format!("timestamp {other:?}"))),
    })
}

fn ts_out(ts: Option<&Timestamp>) -> Golden {
    match ts {
        None => Golden::Null,
        Some(ts) if ts.is_unbound() => Golden::Str(ts.repr()),
        Some(ts) => Golden::map([("ts", Golden::Str(ts.text().to_owned()))]),
    }
}

fn duration_in(desc: &Golden) -> Result<Duration, Error> {
    match desc {
        Golden::Map(_) => dates::duration(desc),
        Golden::Int(seconds) => dates::duration(&Golden::map([
            ("kind", Golden::Str("duration".into())),
            ("class", Golden::Str("pendulum".into())),
            ("seconds", Golden::Int(*seconds)),
        ])),
        other => Err(err(format!("duration {other:?}"))),
    }
}

fn window_in(desc: &Golden) -> Result<TimeWindow, Error> {
    Ok(match desc {
        Golden::Null => TimeWindow::None,
        Golden::Str(s) if s == "unbound" => TimeWindow::Unbound,
        other => TimeWindow::Duration(Box::new(duration_in(other)?)),
    })
}

fn value_in(desc: &Golden) -> Result<Option<Number>, Error> {
    Ok(match desc {
        Golden::Null => None,
        Golden::Map(_) => Some(Number::Float64(desc.get("float64")?.as_f64()?)),
        Golden::Float(x) => Some(Number::Float(*x)),
        #[allow(clippy::cast_precision_loss)]
        Golden::Int(i) => Some(Number::Float(*i as f64)),
        other => return Err(err(format!("value {other:?}"))),
    })
}

fn value_out(value: Option<Number>) -> Golden {
    match value {
        None => Golden::Null,
        Some(Number::Float(x)) => Golden::map([("float", Golden::Float(x))]),
        Some(Number::Float64(x)) => Golden::map([("float64", Golden::Float(x))]),
    }
}

fn record_out(record: &SampleRecord) -> DbResult<Golden> {
    Ok(Golden::map([
        (
            "date_time",
            dates::encode_opt_datetime(record.date_time.as_ref())?,
        ),
        ("value", value_out(record.value)),
    ]))
}

fn position(seq: &SampleSequence, record: Option<&Shared<SampleRecord>>) -> DbResult<Golden> {
    let Some(record) = record else {
        return Ok(Golden::Null);
    };
    for (index, item) in seq.state.records.iter().enumerate() {
        if Rc::ptr_eq(item, record) {
            return Ok(Golden::map([(
                "at",
                Golden::Int(i64::try_from(index).unwrap_or(i64::MAX)),
            )]));
        }
    }
    Ok(Golden::map([("record", record_out(&record.borrow())?)]))
}

fn stats_out(stats: &Stats) -> Golden {
    Golden::List(
        stats
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    Stat::None => Golden::Null,
                    Stat::Bool(b) => Golden::Bool(*b),
                    Stat::Int(i) => Golden::Int(*i),
                    Stat::Float(x) => Golden::Float(*x),
                    Stat::Str(s) => Golden::Str(s.clone()),
                    Stat::Map(entries) => Golden::map([("map", stats_out(entries))]),
                };
                Golden::List(vec![Golden::Str(key.clone()), value])
            })
            .collect(),
    )
}

fn sorted_texts(set: &std::collections::BTreeSet<String>) -> Golden {
    Golden::List(set.iter().map(|s| Golden::Str(s.clone())).collect())
}

fn by_namespace_text<T: Clone>(map: &BTreeMap<Option<String>, T>) -> Vec<(String, T)> {
    let mut out: Vec<(String, T)> = map
        .iter()
        .map(|(ns, v)| (ns.clone().unwrap_or_else(|| "None".to_owned()), v.clone()))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn snapshot(seq: &mut SampleSequence) -> DbResult<Golden> {
    let mut entries: Vec<(String, Golden)> = Vec::new();
    let mut records = Vec::new();
    for record in &seq.state.records {
        records.push(record_out(&record.borrow())?);
    }
    entries.push(("records".into(), Golden::List(records)));
    entries.push(("initialized".into(), Golden::Bool(seq.state.initialized)));
    if seq.state.initialized {
        let state = &seq.state;
        entries.push((
            "sorted".into(),
            Golden::List(
                state
                    .sorted_timestamps
                    .iter()
                    .map(|ts| Golden::Str(ts.text().to_owned()))
                    .collect(),
            ),
        ));
        let mut index: Vec<(&String, &Shared<SampleRecord>)> = state.record_index.iter().collect();
        index.sort_by(|a, b| a.0.cmp(b.0));
        let mut index_nodes = Vec::new();
        for (key, record) in index {
            index_nodes.push(Golden::List(vec![
                Golden::Str(key.clone()),
                position(seq, Some(record))?,
            ]));
        }
        let state = &seq.state;
        entries.push(("index".into(), Golden::List(index_nodes)));
        entries.push((
            "phase".into(),
            Golden::Str(state.load_phase.name().to_owned()),
        ));
        entries.push((
            "loaded_range".into(),
            match &state.loaded_range {
                None => Golden::Null,
                Some((a, b)) => Golden::List(vec![ts_out(Some(a)), ts_out(Some(b))]),
            },
        ));
        entries.push(("dirty".into(), sorted_texts(&state.dirty_timestamps)));
        entries.push(("new".into(), sorted_texts(&state.new_timestamps)));
        entries.push(("deleted".into(), sorted_texts(&state.deleted_timestamps)));
        entries.push((
            "metadata".into(),
            common::describe(state.metadata.as_ref().unwrap_or(&Value::None)),
        ));
        entries.push((
            "storage_initialized".into(),
            Golden::Bool(state.storage_initialized),
        ));
        entries.push(("open_attempted".into(), Golden::Bool(state.open_attempted)));
    }
    let stored = by_namespace_text(&seq.storage.data);
    entries.push((
        "stored".into(),
        Golden::map(stored.into_iter().map(|(ns, data)| {
            (
                ns,
                Golden::List(
                    data.into_iter()
                        .map(|(k, v)| Golden::List(vec![Golden::Bytes(k), Golden::Bytes(v)]))
                        .collect(),
                ),
            )
        })),
    ));
    let metadata = by_namespace_text(&seq.storage.metadata);
    entries.push((
        "stored_metadata".into(),
        Golden::map(metadata.into_iter().map(|(ns, m)| (ns, Golden::Bytes(m)))),
    ));
    entries.push(("is_open".into(), Golden::Bool(seq.storage.is_open)));
    entries.push((
        "calls".into(),
        Golden::List(std::mem::take(&mut seq.storage.log)),
    ));
    entries.push((
        "arrays".into(),
        Golden::List(std::mem::take(&mut seq.arrays)),
    ));
    Ok(Golden::map(entries))
}

// ---------------------------------------------------------------- operations

enum Filter {
    HasValue,
    Raise,
    Gt(f64),
}

fn filter_in(desc: &Golden) -> Result<Option<Filter>, Error> {
    Ok(match desc {
        Golden::Null => None,
        Golden::Str(s) if s == "has_value" => Some(Filter::HasValue),
        Golden::Str(s) if s == "raise" => Some(Filter::Raise),
        Golden::List(items) => Some(Filter::Gt(items[1].as_f64()?)),
        other => return Err(err(format!("filter {other:?}"))),
    })
}

fn index_error() -> DbError {
    DbError::new("IndexError", "list index out of range")
}

fn record_at(
    seq: &SampleSequence,
    index: &Golden,
) -> Result<DbResult<Shared<SampleRecord>>, Error> {
    let index = usize::try_from(index.as_i64()?).map_err(|_| err("index"))?;
    Ok(seq
        .state
        .records
        .get(index)
        .cloned()
        .ok_or_else(index_error))
}

fn opt_ts(desc: &Golden) -> Result<Option<Timestamp>, Error> {
    ts_in(desc)
}

/// One operation; `Err` is a fault of the replay, `Ok(Err)` an exception.
#[allow(clippy::too_many_lines)]
fn run_op(seq: &mut SampleSequence, op: &[Golden]) -> Result<DbResult<Golden>, Error> {
    let name = op[0].as_str()?;
    let args = &op[1..];
    let unit = |r: DbResult<()>| r.map(|()| Golden::Null);
    let int = |r: DbResult<i64>| r.map(Golden::Int);
    Ok(match name {
        "init" => unit(seq.db_ensure_initialized()),
        "insert" => {
            let date_time = match &args[0] {
                Golden::Null => None,
                desc => Some(dates::datetime(desc)?),
            };
            let record = SampleRecord {
                date_time,
                value: value_in(&args[1])?,
            };
            unit(seq.db_insert_record(Rc::new(RefCell::new(record)), args[2].as_bool()?))
        }
        "insert_many" => {
            let mut outcome = Ok(Golden::Null);
            for item in args[0].as_list()? {
                let item = item.as_list()?;
                let record = SampleRecord {
                    date_time: Some(dates::datetime(&item[0])?),
                    value: value_in(&item[1])?,
                };
                if let Err(error) = seq.db_insert_record(Rc::new(RefCell::new(record)), true) {
                    outcome = Err(error);
                    break;
                }
            }
            outcome
        }
        "get" => {
            let target = opt_ts(&args[0])?.ok_or_else(|| err("target"))?;
            let window = window_in(&args[1])?;
            let filter = filter_in(&args[2])?;
            let mut call = |record: &SampleRecord| -> DbResult<bool> {
                match &filter {
                    Some(Filter::HasValue) => Ok(record.value.is_some()),
                    Some(Filter::Raise) => Err(DbError::value("filter refused")),
                    Some(Filter::Gt(x)) => Ok(record.value.is_some_and(|v| v.get() > *x)),
                    None => Ok(true),
                }
            };
            let record_filter: Option<RecordFilter<'_, SampleRecord>> = if filter.is_some() {
                Some(&mut call)
            } else {
                None
            };
            match seq.db_get_record(&target, &window, record_filter) {
                Ok(record) => position(seq, record.as_ref()),
                Err(error) => Err(error),
            }
        }
        "prev" => {
            let ts = opt_ts(&args[0])?.ok_or_else(|| err("ts"))?;
            seq.db_previous_timestamp(&ts).map(|t| ts_out(t.as_ref()))
        }
        "next" => {
            let ts = opt_ts(&args[0])?.ok_or_else(|| err("ts"))?;
            seq.db_next_timestamp(&ts).map(|t| ts_out(t.as_ref()))
        }
        "delete" => {
            let (a, b) = (opt_ts(&args[0])?, opt_ts(&args[1])?);
            int(seq.db_delete_records(a.as_ref(), b.as_ref()))
        }
        "iterate" => {
            let (a, b) = (opt_ts(&args[0])?, opt_ts(&args[1])?);
            match seq.db_iterate_records(a.as_ref(), b.as_ref()) {
                Ok(records) => {
                    let mut out = Vec::new();
                    let mut failure = None;
                    for record in &records {
                        match position(seq, Some(record)) {
                            Ok(node) => out.push(node),
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                    match failure {
                        Some(error) => Err(error),
                        None => Ok(Golden::List(out)),
                    }
                }
                Err(error) => Err(error),
            }
        }
        "mark_dirty" => match record_at(seq, &args[0])? {
            Ok(record) => {
                let record = record.borrow().clone();
                unit(seq.db_mark_dirty_record(&record))
            }
            Err(error) => Err(error),
        },
        "set_value" => match record_at(seq, &args[0])? {
            Ok(record) => {
                record.borrow_mut().value = value_in(&args[1])?;
                Ok(Golden::Null)
            }
            Err(error) => Err(error),
        },
        "retime" => match record_at(seq, &args[0])? {
            Ok(record) => {
                record.borrow_mut().date_time = match &args[1] {
                    Golden::Null => None,
                    desc => Some(dates::datetime(desc)?),
                };
                Ok(Golden::Null)
            }
            Err(error) => Err(error),
        },
        "save" => int(seq.db_save_records()),
        "count" => int(seq.db_count_records()),
        "range" => seq
            .db_timestamp_range()
            .map(|(a, b)| Golden::List(vec![ts_out(a.as_ref()), ts_out(b.as_ref())])),
        "stats" => seq.db_get_stats().map(|s| stats_out(&s)),
        "vacuum" => {
            let hours = match &args[0] {
                Golden::Null => None,
                other => Some(other.as_i64()?),
            };
            let ts = opt_ts(&args[1])?;
            int(seq.db_vacuum(hours, ts.as_ref()))
        }
        "compact" => {
            let tiers = match &args[0] {
                Golden::Null => None,
                other => {
                    let mut tiers = Vec::new();
                    for pair in other.as_list()? {
                        let pair = pair.as_list()?;
                        tiers.push((duration_in(&pair[0])?, duration_in(&pair[1])?));
                    }
                    Some(tiers)
                }
            };
            int(seq.db_compact(tiers))
        }
        "compact_tier" => {
            let (a, b) = (duration_in(&args[0])?, duration_in(&args[1])?);
            int(seq.db_compact_tier(&a, &b))
        }
        "generate" => {
            let start = opt_ts(&args[0])?.ok_or_else(|| err("start"))?;
            let interval = match &args[2] {
                Golden::Null => None,
                other => Some(duration_in(other)?),
            };
            seq.db_generate_timestamps(&start, args[1].as_i64()?, interval.as_ref())
                .map(|list| Golden::List(list.iter().map(|ts| ts_out(Some(ts))).collect()))
        }
        "load" => {
            let (a, b) = (opt_ts(&args[0])?, opt_ts(&args[1])?);
            int(seq.db_load_records(a.as_ref(), b.as_ref()))
        }
        "load_full" => int(seq.db_load_full()),
        "load_initial_window" => {
            let center = opt_ts(&args[0])?;
            unit(seq.db_load_initial_window(center.as_ref()))
        }
        "ensure_loaded" => {
            let (a, b, c) = (opt_ts(&args[0])?, opt_ts(&args[1])?, opt_ts(&args[2])?);
            unit(seq.db_ensure_loaded(a.as_ref(), b.as_ref(), c.as_ref()))
        }
        "search_window" => {
            let center = opt_ts(&args[0])?;
            let window = window_in(&args[1])?;
            seq.search_window(center.as_ref(), &window)
                .map(|(a, b)| Golden::List(vec![ts_out(Some(&a)), ts_out(Some(&b))]))
        }
        "range_covered" => {
            let a = opt_ts(&args[0])?.ok_or_else(|| err("start"))?;
            let b = opt_ts(&args[1])?.ok_or_else(|| err("end"))?;
            Ok(Golden::Bool(seq.db_range_covered(&a, &b)))
        }
        "extend" => {
            let a = opt_ts(&args[0])?.ok_or_else(|| err("start"))?;
            let b = opt_ts(&args[1])?.ok_or_else(|| err("end"))?;
            seq.extend_boundaries(&a, &b)
                .map(|(a, b)| Golden::List(vec![ts_out(Some(&a)), ts_out(Some(&b))]))
        }
        "get_compact_state" => {
            let interval = duration_in(&args[0])?;
            seq.db_get_compact_state(&interval)
                .map(|t| ts_out(t.as_ref()))
        }
        "set_compact_state" => {
            let interval = duration_in(&args[0])?;
            let ts = opt_ts(&args[1])?.ok_or_else(|| err("cutoff"))?;
            unit(seq.db_set_compact_state(&interval, &ts))
        }
        "keep_duration" => match seq.db_keep_duration() {
            Ok(None) => Ok(Golden::Null),
            Ok(Some(d)) => dates::encode_duration(&d).map_err(DbError::from),
            Err(error) => Err(error),
        },
        "compact_tiers" => seq.db_compact_tiers().map(|tiers| {
            Golden::List(
                tiers
                    .iter()
                    .map(|(a, b)| {
                        Golden::List(vec![
                            Golden::Float(a.total_seconds()),
                            Golden::Float(b.total_seconds()),
                        ])
                    })
                    .collect(),
            )
        }),
        "reset" => {
            seq.db_reset_state();
            Ok(Golden::Null)
        }
        "config" => return Err(err("config is not used by the scripts")),
        "set_open" => {
            seq.storage.is_open = args[0].as_bool()?;
            Ok(Golden::Null)
        }
        "fail" => {
            seq.storage.failures.insert(
                args[0].as_str()?.to_owned(),
                (args[1].as_str()?.to_owned(), args[2].as_str()?.to_owned()),
            );
            Ok(Golden::Null)
        }
        "store" => {
            let record = SampleRecord {
                date_time: Some(dates::datetime(&args[0])?),
                value: value_in(&args[1])?,
            };
            let ts = Timestamp::from_datetime(record.date_time.as_ref())
                .map_err(|e| err(e.to_string()))?;
            let dump = record.model_dump().map_err(|e| err(e.to_string()))?;
            let data =
                pickle::dumps(&dump, pickle::HIGHEST_PROTOCOL).map_err(|e| err(e.to_string()))?;
            match seq.db_namespace() {
                Ok(ns) => {
                    seq.storage
                        .data
                        .entry(Some(ns))
                        .or_default()
                        .insert(ts.key(), data);
                    Ok(Golden::Null)
                }
                Err(error) => Err(error),
            }
        }
        "store_raw" => {
            seq.storage
                .data
                .entry(Some(args[0].as_str()?.to_owned()))
                .or_default()
                .insert(args[1].as_bytes()?.to_vec(), args[2].as_bytes()?.to_vec());
            Ok(Golden::Null)
        }
        "store_metadata" => {
            seq.storage.metadata.insert(
                Some(args[0].as_str()?.to_owned()),
                args[1].as_bytes()?.to_vec(),
            );
            Ok(Golden::Null)
        }
        other => return Err(err(format!("unknown operation {other}"))),
    })
}

fn new_sequence(setup: &Golden) -> Result<SampleSequence, Error> {
    let config = setup.get("config")?;
    let opt_int = |key: &str| -> Result<Option<i64>, Error> {
        match config.get(key)? {
            Golden::Null => Ok(None),
            other => Ok(Some(other.as_i64()?)),
        }
    };
    let config = DatabaseConfig {
        provider: match config.get("provider")? {
            Golden::Null => None,
            other => Some(other.as_str()?.to_owned()),
        },
        compression_level: config.get("compression_level")?.as_i64()?,
        initial_load_window_h: opt_int("initial_load_window_h")?,
        keep_duration_h: opt_int("keep_duration_h")?,
        autosave_interval_sec: opt_int("autosave_interval_sec")?,
        ..DatabaseConfig::default()
    };
    let tiers = match setup.as_map()?.get("tiers") {
        None | Some(Golden::Null) => None,
        Some(other) => {
            let mut tiers = Vec::new();
            for pair in other.as_list()? {
                let pair = pair.as_list()?;
                tiers.push((duration_in(&pair[0])?, duration_in(&pair[1])?));
            }
            Some(tiers)
        }
    };
    Ok(SampleSequence {
        state: RecordState::default(),
        storage: MemoryStorage {
            is_open: setup.get("open")?.as_bool()?,
            opens: setup.get("opens")?.as_bool()?,
            ..MemoryStorage::default()
        },
        config,
        namespace: match setup.get("namespace")? {
            Golden::Null => None,
            other => Some(other.as_str()?.to_owned()),
        },
        keys: setup
            .get("keys")?
            .as_list()?
            .iter()
            .map(|k| k.as_str().map(str::to_owned))
            .collect::<Result<_, _>>()?,
        tiers,
        arrays: Vec::new(),
    })
}

fn run_script(setup: &Golden, ops: &Golden) -> Result<Golden, Error> {
    let mut seq = new_sequence(setup)?;
    let mut steps = Vec::new();
    for op in ops.as_list()? {
        let outcome = match run_op(&mut seq, op.as_list()?)? {
            Ok(value) => Golden::map([("value", value)]),
            Err(error) => Golden::map([(
                "error",
                Golden::List(vec![
                    Golden::Str(error.class_name.to_owned()),
                    Golden::Str(error.message.clone()),
                ]),
            )]),
        };
        let state = snapshot(&mut seq).map_err(|e| err(e.to_string()))?;
        steps.push(Golden::map([("outcome", outcome), ("state", state)]));
    }
    Ok(Golden::List(steps))
}

/// The process of the recorder: `TZ=UTC` and the frozen clock of the target.
fn frozen_context<T>(f: impl FnOnce() -> T) -> T {
    use eos_time::context::{Clock, Context, Environ, with_context};
    use eos_time::tzdb::TzSource;
    let context = Context::new(
        TzSource::Bundled,
        Environ::tz("UTC"),
        Clock::Frozen(1_718_446_830_123_456),
    );
    with_context(context, f)
}

fn replay(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let result = frozen_context(|| run_script(call.arg("setup")?, call.arg("ops")?))?;
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_script_of_hand_made_scripts() -> Result<(), Error> {
    replay("database/records/mixin/run_script")
}

#[test]
fn run_script_each_of_random_scripts() -> Result<(), Error> {
    replay("database/records/mixin/run_script_each")
}

// ---------------------------------------------------------------- NoDB

fn nodb_calls(namespace: Option<&str>, data: &[u8]) -> Golden {
    use eos_database::backend::{BackendConfig, DatabaseBackend, NoDb};
    let mut backend = NoDb::new(BackendConfig {
        data_folder_path: std::path::PathBuf::from("/data"),
        compression_level: 9,
    });
    let mut steps = Vec::new();
    let mut step = |name: &str, outcome: DbResult<Golden>| {
        let outcome = match outcome {
            Ok(value) => Golden::map([("value", value)]),
            Err(error) => Golden::map([(
                "error",
                Golden::List(vec![
                    Golden::Str(error.class_name.to_owned()),
                    Golden::Str(error.message),
                ]),
            )]),
        };
        steps.push(Golden::List(vec![Golden::Str(name.to_owned()), outcome]));
    };
    let unit = |r: DbResult<()>| r.map(|()| Golden::Null);
    let key = KeyBound::key(data);
    step(
        "provider_id",
        Ok(Golden::Str(backend.provider_id().to_owned())),
    );
    step("is_open", Ok(Golden::Bool(backend.is_open())));
    step(
        "storage_path",
        Ok(Golden::Str(backend.storage_path().display().to_string())),
    );
    step(
        "compression_level",
        Ok(Golden::Int(backend.compression_level())),
    );
    step("compression", Ok(Golden::Bool(backend.compression())));
    step("open", unit(backend.open(namespace)));
    step(
        "default_namespace",
        Ok(ns_node(backend.default_namespace.as_deref())),
    );
    step("flush", unit(backend.flush(namespace)));
    step(
        "set_metadata",
        unit(backend.set_metadata(Some(data), namespace)),
    );
    step(
        "get_metadata",
        backend
            .get_metadata(namespace)
            .map(|m| m.map_or(Golden::Null, Golden::Bytes)),
    );
    step(
        "save_records",
        backend
            .save_records(&[(data.to_vec(), data.to_vec())], namespace)
            .map(Golden::Int),
    );
    step(
        "delete_records",
        backend
            .delete_records(&[data.to_vec()], namespace)
            .map(Golden::Int),
    );
    step(
        "iterate_records",
        backend
            .iterate_records(Some(&key), None, namespace, false)
            .map(|items| {
                Golden::List(
                    items
                        .into_iter()
                        .map(|(k, v)| Golden::List(vec![Golden::Bytes(k), Golden::Bytes(v)]))
                        .collect(),
                )
            }),
    );
    step(
        "count_records",
        backend
            .count_records(None, Some(&key), namespace)
            .map(Golden::Int),
    );
    step(
        "get_key_range",
        backend.get_key_range(namespace).map(|(a, b)| {
            Golden::List(vec![
                a.map_or(Golden::Null, Golden::Bytes),
                b.map_or(Golden::Null, Golden::Bytes),
            ])
        }),
    );
    step(
        "get_backend_stats",
        backend.get_backend_stats(namespace).map(|s| stats_out(&s)),
    );
    step(
        "serialize_data",
        backend.serialize_data(data).map(Golden::Bytes),
    );
    step(
        "deserialize_data",
        backend.deserialize_data(data).map(Golden::Bytes),
    );
    step("close", unit(backend.close()));
    Golden::List(steps)
}

#[test]
fn nodb_calls_of_every_method() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/records/nodb/nodb_calls")?.calls {
        let namespace = match call.arg("namespace")? {
            Golden::Null => None,
            other => Some(other.as_str()?.to_owned()),
        };
        let data = call.arg("data")?.as_bytes()?;
        report.add(call.compare_result(nodb_calls(namespace.as_deref(), data)));
    }
    report.finish();
    Ok(())
}
