//! `thermal/thermalabsences.py`: reported absences, kept in a JSON file of the EOS data
//! folder (written to `<name>.tmp`, then moved over the file), combined with the learned
//! presence by the planner.
//!
//! The implicit inputs of the reference are inputs here: the file operations ([`Fs`] of
//! `eos-core`, relative names relative to the working folder of the process), the clock
//! (`to_datetime(in_timezone="UTC")` reads the clock of the `eos-time` context), the id
//! source (`uuid.uuid4()`: [`StoreIo::uuid4`]) and the log (`logger.error`:
//! [`StoreIo::log_error`]).

use std::cmp::Ordering;
use std::fs;
use std::io::{self, Write as _};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use eos_core::pathlib::{Fs, PyPath, os_error};
use eos_core::pytext;
use eos_pydantic::errors::LocItem;
use eos_pydantic::model::{model_copy, model_validate};
use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::serialize::{DumpOptions, model_dump_json};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value, try_py_eq};
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::{as_datetime, as_time, from_datetime, from_time};
use eos_pydantic_time::value::fn_error;
use eos_time::datetime::{DateTime, Units, convert};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::error::PyError;
use eos_time::timedelta::Num;
use eos_time::tz::{self, Tz, TzArg};

use crate::error::{Error, Result};
use crate::fields::{build, datetime_field, get, str_dict};
use crate::presence::{attach_zone, no_tzinfo, pendulum_timezone, presence_absence, utc_convert};
use crate::pyjson::{self, LONE_SURROGATE};
use crate::thermalmodels::model_after;

/// The most stored absences after expiry (`MAX_ENTRIES`).
pub const MAX_ENTRIES: usize = 64;

/// `_instant(value)`: `to_datetime(UTC.convert(value), in_timezone="UTC")`, the instant of an
/// aware value (its offset and fold kept), a naive one read as UTC.
///
/// # Errors
///
/// The errors of `to_datetime`.
pub fn instant(value: &DateTime) -> Result<DateTime> {
    in_utc(convert(&tz::utc(), value, false)?)
}

/// `to_datetime(value, in_timezone="UTC")`.
fn in_utc(value: DateTime) -> Result<DateTime> {
    match to_datetime(
        &Input::DateTime(value),
        &Input::None,
        &Input::Str("UTC".into()),
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(text) => Err(Error::Type(format!("to_datetime returned {text}"))),
    }
}

/// `to_datetime(in_timezone="UTC")`: the clock of the context, in UTC.
pub(crate) fn clock_now() -> Result<DateTime> {
    match to_datetime(
        &Input::None,
        &Input::None,
        &Input::Str("UTC".into()),
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(text) => Err(Error::Type(format!("to_datetime returned {text}"))),
    }
}

/// `_instant` in a validator.
fn instant_fn(value: &DateTime) -> std::result::Result<DateTime, FnError> {
    let converted = utc_convert(value)?;
    in_utc(converted).map_err(|e| FnError::Value(format!("{e}")))
}

/// `AbsenceInput`: the body of a new or replaced absence (`start` defaults to now, `end`
/// `None`: until revoked). Date-times may be naive.
#[must_use]
pub fn absence_input() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("AbsenceInput")
            .config(Config {
                extra: Extra::Forbid,
                ..Config::default()
            })
            .field(
                "start",
                Type::optional(pt::datetime()),
                Field::default(Value::None),
            )
            .field(
                "end",
                Type::optional(pt::datetime()),
                Field::default(Value::None),
            )
            .field(
                "zone_ids",
                Type::list(Type::Str),
                Field::factory("list", || Value::List(Vec::new())).max_length(16),
            )
            .field(
                "label",
                Type::optional(Type::Str),
                Field::default(Value::None).max_length(80),
            )
            .build()
    })
}

/// `AbsenceRecord`: one stored absence, with aware bounds and a positive period.
#[must_use]
pub fn absence_record() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("AbsenceRecord")
            .config(Config {
                extra: Extra::Forbid,
                ..Config::default()
            })
            .field("id", Type::Str, Field::required())
            .field("start", pt::datetime(), Field::required())
            .field(
                "end",
                Type::optional(pt::datetime()),
                Field::default(Value::None),
            )
            .field(
                "zone_ids",
                Type::list(Type::Str),
                Field::factory("list", || Value::List(Vec::new())).max_length(16),
            )
            .field(
                "label",
                Type::optional(Type::Str),
                Field::default(Value::None).max_length(80),
            )
            .model_validator(
                "validate_period",
                model_after(|model| {
                    let start = datetime_field(model, "start")?;
                    let end = match get(model, "end") {
                        Some(Value::None) => None,
                        _ => Some(datetime_field(model, "end")?),
                    };
                    if start.tz.is_none() || end.is_some_and(|end| end.tz.is_none()) {
                        return Err(FnError::Value(
                            "Stored absence bounds must be timezone aware".into(),
                        ));
                    }
                    if let Some(end) = end {
                        let order = instant_fn(end)?
                            .py_cmp(&instant_fn(start)?)
                            .map_err(|e| fn_error(&e))?;
                        if order != Ordering::Greater {
                            return Err(FnError::Value(
                                "Absence end must be after its start".into(),
                            ));
                        }
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// The attribute `name` of a model instance, or the `AttributeError` of reading it.
fn attribute<'a>(instance: &'a Value, name: &str) -> Result<&'a Value> {
    get(instance, name).ok_or_else(|| Error::Other {
        class: "AttributeError",
        message: format!(
            "'{}' object has no attribute '{name}'",
            instance.type_name()
        ),
    })
}

/// The date-time of the attribute `name` of a stored record.
fn record_datetime(record: &Value, name: &str) -> Result<DateTime> {
    let value = attribute(record, name)?;
    as_datetime(value)
        .cloned()
        .ok_or_else(|| Error::Type(format!("AbsenceRecord.{name} is no date-time")))
}

/// The optional end of a stored record.
fn record_end(record: &Value) -> Result<Option<DateTime>> {
    match attribute(record, "end")? {
        Value::None => Ok(None),
        _ => record_datetime(record, "end").map(Some),
    }
}

/// `record.as_absence()`: the record as a `PresenceAbsence` for the planner.
///
/// # Errors
///
/// The `ValidationError` of `PresenceAbsence`.
pub fn as_absence(record: &Value) -> Result<Value> {
    let zone_ids = match attribute(record, "zone_ids")? {
        Value::List(items) | Value::Tuple(items) => Value::List(items.clone()),
        other => {
            return Err(Error::Type(format!(
                "'{}' object is not iterable",
                other.type_name()
            )));
        }
    };
    build(
        presence_absence(),
        vec![
            ("start", attribute(record, "start")?.clone()),
            ("end", attribute(record, "end")?.clone()),
            ("zone_ids", zone_ids),
            ("label", attribute(record, "label")?.clone()),
        ],
    )
}

/// `record.active_at(now)`: `start <= now < end` as instants (`end` `None`: no end).
///
/// # Errors
///
/// The errors of `_instant`.
pub fn active_at(record: &Value, now: &DateTime) -> Result<bool> {
    let now = instant(now)?;
    if instant(&record_datetime(record, "start")?)?.py_cmp(&now)? == Ordering::Greater {
        return Ok(false);
    }
    match record_end(record)? {
        None => Ok(true),
        Some(end) => Ok(now.py_cmp(&instant(&end)?)? == Ordering::Less),
    }
}

/// The implicit inputs of the store that are no files: the id source and the log.
pub struct StoreIo {
    /// `uuid.uuid4()`: the 16 bytes of a new id (the store keeps the first 12 hex digits).
    pub uuid4: Box<dyn FnMut() -> [u8; 16] + Send>,
    /// `logger.error(message)`.
    pub log_error: Box<dyn FnMut(&str) + Send>,
}

/// `AbsenceStore`: the thread-safe JSON store; every change is written before it is
/// reported.
pub struct AbsenceStore {
    fs: Fs,
    path: PyPath,
    tz: Tz,
    retention_days: i64,
    io: Mutex<StoreIo>,
}

/// The `OSError` of a call that names no file (`write` of an open file).
fn os_error_unnamed(error: &io::Error) -> PyError {
    let mut e = os_error(error, b"");
    if let Some(stem) = e.message.strip_suffix(": ''") {
        e.message = stem.to_owned();
    }
    e
}

/// `path.with_name(name)`.
fn with_name(path: &PyPath, name: &[u8]) -> Result<PyPath> {
    if path.name().is_empty() {
        return Err(Error::value(format!(
            "PosixPath({}) has an empty name",
            path.repr()
        )));
    }
    Ok(path.parent().join(name))
}

/// `os.replace(source, target)`.
fn os_replace(fs: &Fs, source: &PyPath, target: &PyPath) -> Result<()> {
    if source.as_bytes().contains(&0) || target.as_bytes().contains(&0) {
        return Err(Error::value("embedded null byte"));
    }
    fs::rename(fs.os_path(source), fs.os_path(target)).map_err(|error| {
        let mut e = os_error(&error, source.as_bytes());
        e.message = format!("{} -> {}", e.message, target.repr());
        Error::from(e)
    })
}

/// `path.write_text(text, encoding="utf-8")`.
fn write_text(fs: &Fs, path: &PyPath, text: &str) -> Result<()> {
    if path.as_bytes().contains(&0) {
        return Err(Error::value("embedded null byte"));
    }
    let mut file = fs::File::create(fs.os_path(path))
        .map_err(|e| Error::from(os_error(&e, path.as_bytes())))?;
    file.write_all(text.as_bytes())
        .map_err(|e| Error::from(os_error_unnamed(&e)))
}

/// `raw["absences"]` of the loaded file.
fn absences_of(raw: &Value) -> Result<&Value> {
    let not_subscriptable =
        |name: &str| Error::Type(format!("'{name}' object is not subscriptable"));
    match raw {
        Value::Dict(dict) => dict.get_str("absences").ok_or_else(|| Error::Other {
            class: "KeyError",
            message: "'absences'".to_owned(),
        }),
        Value::List(_) => Err(Error::Type(
            "list indices must be integers or slices, not str".to_owned(),
        )),
        Value::Str(_) => Err(Error::Type(
            "string indices must be integers, not 'str'".to_owned(),
        )),
        other => Err(not_subscriptable(&other.type_name())),
    }
}

/// `[AbsenceRecord.model_validate(row) for row in value]` for a loaded JSON value: each
/// item is built and validated in turn, and the first invalid one ends the loop, so a
/// value of the wrong type (a long string, a dict) costs one item, not one per character
/// or key.
fn validate_rows(value: &Value) -> Result<Vec<Value>> {
    let validate =
        |row: &Value| model_validate(absence_record(), row, None).map_err(Error::from_model);
    match value {
        Value::List(items) => items.iter().map(validate).collect(),
        Value::Dict(dict) => dict.iter().map(|(key, _)| validate(key)).collect(),
        Value::Str(text) => text
            .chars()
            .map(|c| validate(&Value::Str(c.to_string())))
            .collect(),
        other => Err(Error::Type(format!(
            "'{}' object is not iterable",
            other.type_name()
        ))),
    }
}

/// What is wrong with the file, without its content: who is away when is private. The text
/// of a `ValidationError` quotes the rejected values and unknown keys. Here it is the fields
/// and the types of the errors, at most five. The other errors name positions and types.
fn damage(error: &Error) -> String {
    const SHOWN: usize = 5;
    let Error::Validation(error) = error else {
        return error.to_string();
    };
    let known = |name: &str| absence_record().fields.iter().any(|f| f.name == name);
    let errors: Vec<_> = error
        .errors
        .iter()
        .take(SHOWN)
        .map(|line| {
            let field: Vec<_> = line
                .loc
                .iter()
                .map(|item| match item {
                    LocItem::Str(name) if !known(name) => "unknown field".to_owned(),
                    item => item.to_string(),
                })
                .collect();
            let kind = &line.kind.type_name;
            if field.is_empty() {
                kind.clone()
            } else {
                format!("{}: {kind}", field.join("."))
            }
        })
        .collect();
    let more = if error.errors.len() > SHOWN {
        ", ..."
    } else {
        ""
    };
    format!("invalid absence, {}{more}", errors.join(", "))
}

/// `json.loads(record.model_dump_json())`.
fn record_json(record: &Value) -> Result<Value> {
    let text =
        model_dump_json(record, &DumpOptions::default(), None).map_err(|e| Error::Other {
            class: e.class,
            message: e.message,
        })?;
    pyjson::loads(&text)
}

impl AbsenceStore {
    /// `AbsenceStore(path, timezone_name, history_days)`: entries are kept until
    /// `history_days + 2` days after their end.
    ///
    /// # Errors
    ///
    /// The errors of `Timezone(timezone_name)`; `OverflowError` for `history_days` beyond
    /// 64 bits.
    pub fn new(
        fs: Fs,
        path: impl AsRef<[u8]>,
        timezone_name: &str,
        history_days: i64,
        io: StoreIo,
    ) -> Result<Self> {
        let path = PyPath::new(path);
        let tz = pendulum_timezone(timezone_name)?;
        let retention_days = history_days.checked_add(2).ok_or_else(|| Error::Other {
            class: "OverflowError",
            message: "Python int too large to convert to C long".to_owned(),
        })?;
        Ok(Self {
            fs,
            path,
            tz,
            retention_days,
            io: Mutex::new(io),
        })
    }

    /// The path of the file.
    #[must_use]
    pub fn path(&self) -> &PyPath {
        &self.path
    }

    fn io(&self) -> std::sync::MutexGuard<'_, StoreIo> {
        self.io.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `_aware(value)`: a naive value with the zone of the store attached.
    fn aware(&self, value: &Value) -> Result<Value> {
        if let Some(dt) = as_datetime(value) {
            if dt.tz.is_some() {
                return Ok(value.clone());
            }
            return Ok(from_datetime(attach_zone(dt, &self.tz)?));
        }
        if let Some(time) = as_time(value) {
            // `time.replace(tzinfo=zone)`: AbsenceRecord then refuses the time.
            if time.is_aware() {
                return Ok(value.clone());
            }
            return Ok(from_time(time.with_tz(Some(self.tz.clone()))));
        }
        Err(no_tzinfo(value))
    }

    /// `_read()`: the stored records; a file that cannot be read or holds no valid records
    /// is moved to `<name>.damaged-<epoch seconds>` and an error logged.
    fn read(&self, io: &mut StoreIo) -> Result<Vec<Value>> {
        if !self.fs.exists(&self.path)? {
            return Ok(Vec::new());
        }
        match self.load() {
            Ok(rows) => Ok(rows),
            Err(error) if error_class(&error) == LONE_SURROGATE => Err(error),
            Err(error) => {
                let stamp = clock_now()?.int_timestamp()?;
                let mut name = self.path.name().to_vec();
                name.extend_from_slice(format!(".damaged-{stamp}").as_bytes());
                let backup = with_name(&self.path, &name)?;
                os_replace(&self.fs, &self.path, &backup)?;
                (io.log_error)(&format!(
                    "Absence store unreadable ({}); moved to {}, starting empty",
                    damage(&error),
                    pytext::fs_text(backup.name())
                ));
                Ok(Vec::new())
            }
        }
    }

    fn load(&self) -> Result<Vec<Value>> {
        let text = self.fs.read_text(&self.path)?;
        let raw = pyjson::loads(&text)?;
        validate_rows(absences_of(&raw)?)
    }

    /// `_write(rows, now)`: drop the entries that ended more than the retention before
    /// `now` (in local calendar days), then write the file.
    fn write(&self, rows: Vec<Value>, now: &DateTime) -> Result<()> {
        let local_now = instant(now)?.in_timezone(&TzArg::Tz(self.tz.clone()))?;
        let cutoff = in_utc(local_now.subtract(&Units {
            days: Num::Int(self.retention_days),
            ..Units::default()
        })?)?;
        let mut kept = Vec::with_capacity(rows.len());
        for row in rows {
            let keep = match record_end(&row)? {
                None => true,
                Some(end) => instant(&end)?.py_cmp(&cutoff)? == Ordering::Greater,
            };
            if keep {
                kept.push(row);
            }
        }
        if kept.len() > MAX_ENTRIES {
            return Err(Error::value(format!(
                "At most {MAX_ENTRIES} stored absences"
            )));
        }
        let absences = kept
            .iter()
            .map(record_json)
            .collect::<Result<Vec<Value>>>()?;
        let payload = str_dict(vec![
            ("version", Value::from(1)),
            ("absences", Value::List(absences)),
        ]);
        let mut name = self.path.name().to_vec();
        name.extend_from_slice(b".tmp");
        let tmp = with_name(&self.path, &name)?;
        write_text(&self.fs, &tmp, &pyjson::dumps_indented(&payload, 1)?)?;
        os_replace(&self.fs, &tmp, &self.path)
    }

    /// `_record(body, now, ident)`.
    fn record(&self, body: &Value, now: &DateTime, ident: &str) -> Result<Value> {
        let start = match attribute(body, "start")? {
            Value::None => from_datetime(now.clone()),
            start => self.aware(start)?,
        };
        let end = match attribute(body, "end")? {
            Value::None => Value::None,
            end => self.aware(end)?,
        };
        build(
            absence_record(),
            vec![
                ("id", Value::from(ident)),
                ("start", start),
                ("end", end),
                ("zone_ids", attribute(body, "zone_ids")?.clone()),
                ("label", attribute(body, "label")?.clone()),
            ],
        )
    }

    fn sorted_entries(&self, io: &mut StoreIo) -> Result<Vec<Value>> {
        let rows = self.read(io)?;
        let mut keyed = Vec::with_capacity(rows.len());
        for row in rows {
            let key = instant(&record_datetime(&row, "start")?)?;
            keyed.push((key, row));
        }
        let mut failure = None;
        keyed.sort_by(|a, b| {
            a.0.py_cmp(&b.0).unwrap_or_else(|error| {
                failure.get_or_insert(error);
                Ordering::Equal
            })
        });
        if let Some(error) = failure {
            return Err(error.into());
        }
        Ok(keyed.into_iter().map(|(_, row)| row).collect())
    }

    /// `entries()`: all stored entries, oldest start first (a stable sort).
    ///
    /// # Errors
    ///
    /// The errors of reading the file that are no damage (`OSError` of `exists`, of moving
    /// a damaged file, [`LONE_SURROGATE`]).
    pub fn entries(&self) -> Result<Vec<Value>> {
        let mut io = self.io();
        self.sorted_entries(&mut io)
    }

    /// `planning_absences()`: the entries as `PresenceAbsence` instances.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::entries`], and the `ValidationError` of `PresenceAbsence`.
    pub fn planning_absences(&self) -> Result<Vec<Value>> {
        self.entries()?.iter().map(as_absence).collect()
    }

    /// `add(body, now)`: store a new absence (`body` an `AbsenceInput`) with a new id and
    /// return it. `now` `None`: the clock.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::entries`]; the `ValidationError` of the record; the
    /// `AttributeError` of a body field that holds no date-time; `ValueError` for more than
    /// [`MAX_ENTRIES`] entries; the `OSError` of writing.
    pub fn add(&self, body: &Value, now: Option<&DateTime>) -> Result<Value> {
        let now = now_or_clock(now)?;
        let mut io = self.io();
        let mut rows = self.read(&mut io)?;
        let bytes = (io.uuid4)();
        let ident: String = bytes[..6].iter().map(|b| format!("{b:02x}")).collect();
        let record = self.record(body, &now, &ident)?;
        rows.push(record.clone());
        self.write(rows, &now)?;
        Ok(record)
    }

    /// `replace(ident, body, now)`: create or replace the entry with the id `ident`.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::add`].
    pub fn replace(&self, ident: &str, body: &Value, now: Option<&DateTime>) -> Result<Value> {
        let now = now_or_clock(now)?;
        let mut io = self.io();
        let mut rows = Vec::new();
        for row in self.read(&mut io)? {
            if attribute(&row, "id")?.as_str_like() != Some(ident) {
                rows.push(row);
            }
        }
        let record = self.record(body, &now, ident)?;
        rows.push(record.clone());
        self.write(rows, &now)?;
        Ok(record)
    }

    /// `revoke(ident, now)`: back home. An entry that starts after `now - 60 s` is deleted;
    /// a running one gets `end = now` (unvalidated, as `model_copy` sets it) and is kept for
    /// learning; an ended one stays. The file is written in every case but a missing id.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::add`].
    pub fn revoke(&self, ident: &str, now: Option<&DateTime>) -> Result<Option<Value>> {
        let now = now_or_clock(now)?;
        let now_instant = instant(&now)?;
        let mut io = self.io();
        let mut rows = self.read(&mut io)?;
        let mut found = None;
        for (index, row) in rows.iter().enumerate() {
            if attribute(row, "id")?.as_str_like() == Some(ident) {
                found = Some(index);
                break;
            }
        }
        let Some(position) = found else {
            return Ok(None);
        };
        let mut target = rows[position].clone();
        let threshold = now_instant.subtract(&Units {
            seconds: Num::Int(60),
            ..Units::default()
        })?;
        let start = instant(&record_datetime(&target, "start")?)?;
        if start.py_cmp(&threshold)? == Ordering::Greater {
            // `rows.remove(target)`: the first row equal to the target, or the target.
            let mut first = position;
            for (index, row) in rows.iter().enumerate().take(position) {
                if try_py_eq(row, &target).map_err(|e| Error::raised(&e))? {
                    first = index;
                    break;
                }
            }
            rows.remove(first);
        } else {
            let running = match record_end(&target)? {
                None => true,
                Some(end) => instant(&end)?.py_cmp(&now_instant)? == Ordering::Greater,
            };
            if running {
                target = model_copy(
                    &target,
                    Some(vec![("end".to_owned(), from_datetime(now.clone()))]),
                    false,
                );
                for row in &mut rows {
                    if attribute(row, "id")?.as_str_like() == Some(ident) {
                        *row = target.clone();
                    }
                }
            }
        }
        self.write(rows, &now)?;
        Ok(Some(target))
    }

    /// `back_home(now)`: end every running absence now; the revoked records.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::revoke`].
    pub fn back_home(&self, now: Option<&DateTime>) -> Result<Vec<Value>> {
        let now = now_or_clock(now)?;
        let mut ended = Vec::new();
        for record in self.entries()? {
            if active_at(&record, &now)? {
                let ident = attribute(&record, "id")?
                    .as_str_like()
                    .map(str::to_owned)
                    .ok_or_else(|| Error::Type("AbsenceRecord.id is no str".to_owned()))?;
                if let Some(result) = self.revoke(&ident, Some(&now))? {
                    ended.push(result);
                }
            }
        }
        Ok(ended)
    }

    /// `summary(now)`: the entries, the running and the next one, with their bounds in the
    /// zone of the store, `now` and the zone name.
    ///
    /// # Errors
    ///
    /// As [`AbsenceStore::entries`].
    pub fn summary(&self, now: Option<&DateTime>) -> Result<Value> {
        let now = now_or_clock(now)?;
        let now_instant = instant(&now)?;
        let rows = self.entries()?;
        let mut active = None;
        for row in &rows {
            if active_at(row, &now)? {
                active = Some(row);
                break;
            }
        }
        let mut upcoming = None;
        for row in &rows {
            let start = instant(&record_datetime(row, "start")?)?;
            if start.py_cmp(&now_instant)? == Ordering::Greater {
                upcoming = Some(row);
                break;
            }
        }
        let zone = TzArg::Tz(self.tz.clone());
        let local = |record: Option<&Value>| -> Result<Value> {
            let Some(record) = record else {
                return Ok(Value::None);
            };
            let mut data = record_json(record)?;
            let start = instant(&record_datetime(record, "start")?)?
                .in_timezone(&zone)?
                .isoformat('T')?;
            let end = match record_end(record)? {
                None => Value::None,
                Some(end) => {
                    Value::from(instant(&end)?.in_timezone(&zone)?.isoformat('T')?.as_str())
                }
            };
            if let Value::Dict(dict) = &mut data {
                dict.insert(Value::from("start"), Value::from(start.as_str()));
                dict.insert(Value::from("end"), end);
            }
            Ok(data)
        };
        let absences = rows
            .iter()
            .map(|row| local(Some(row)))
            .collect::<Result<Vec<Value>>>()?;
        let mut summary = Dict::new();
        summary.insert(
            Value::from("now"),
            Value::from(now_instant.in_timezone(&zone)?.isoformat('T')?.as_str()),
        );
        summary.insert(
            Value::from("timezone"),
            Value::from(self.tz.str()?.as_str()),
        );
        summary.insert(Value::from("active"), local(active)?);
        summary.insert(Value::from("next"), local(upcoming)?);
        summary.insert(Value::from("absences"), Value::List(absences));
        Ok(Value::Dict(summary))
    }
}

/// `now or to_datetime(in_timezone="UTC")` (a date-time is always true).
fn now_or_clock(now: Option<&DateTime>) -> Result<DateTime> {
    match now {
        Some(now) => Ok(now.clone()),
        None => clock_now(),
    }
}

/// The class name of an error.
fn error_class(error: &Error) -> &'static str {
    use eos_numeric::PyException as _;
    error.class_name()
}
