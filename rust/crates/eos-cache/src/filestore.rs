//! `CacheFileRecord`, `CacheFileStore`, `cache_clear`, `cache_load` and `cache_save` of
//! `core/cache.py`: cache files by key and validity, in the folder of the configuration
//! (`config.cache.path()`), with their index in `cachefilestore.json`.
//!
//! The clock is the one of `eos-time` (every `to_datetime()` without an argument reads
//! it, as in the reference). The folder comes through the registry: the crate of the
//! configuration registers `config.cache.path()` ([`register_cache_path`]); without a
//! configuration (`get_config()` raises), without the hook or when it fails or returns
//! `None`, the store logs `Path for cache files missing. Please configure!` and uses the
//! temporary folder of the system, as the reference does for any exception there.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pyjson::{self, DumpsOptions, Indent};
use eos_pydantic::errors::{ErrorKind, InputType, LineError, LocItem, ValidationError};
use eos_pydantic::value::{Dict, Int, Value};
use eos_time::datetime::{DateTime, DtClass, Units};
use eos_time::datetimeutil::{Formatted, Input, compare_datetimes, to_datetime, to_duration};
use eos_time::duration::{DurClass, Duration};
use eos_time::pystr;
use eos_time::timedelta::Num;

use crate::coreabc::{ConfigInit, Handle, Instance, Registry, Singleton, object_init};
use crate::log::Level;
use crate::pyfile::{self, PyFile};

// ---------------------------------------------------------------- the folder

/// `config.cache.path()` for a handle of the configuration: the folder or `None`.
pub type CachePathFn =
    Arc<dyn Fn(&Handle) -> eos_time::error::PyResult<Option<PathBuf>> + Send + Sync>;

/// The registered `config.cache.path()` (a class variable of the registry).
#[derive(Default)]
struct CachePathHook(Mutex<Option<CachePathFn>>);

/// Registers `config.cache.path()` for the store's folder (the crate of the configuration
/// does, with `CacheCommonSettings::path`).
pub fn register_cache_path(registry: &Registry, path: CachePathFn) {
    *lock(&registry.class_vars::<CachePathHook>().0) = Some(path);
}

/// `tempfile.tempdir`: the temporary folder of the system once it is known.
#[derive(Default)]
struct TempDir(Mutex<Option<PathBuf>>);

/// `tempfile.tempdir = folder` (`None`: found again by [`pyfile::default_tempdir`]).
pub fn set_tempdir(registry: &Registry, folder: Option<PathBuf>) {
    *lock(&registry.class_vars::<TempDir>().0) = folder;
}

/// `tempfile.gettempdir()`.
fn gettempdir(registry: &Registry) -> PyResult<PathBuf> {
    let vars = registry.class_vars::<TempDir>();
    let mut tempdir = lock(&vars.0);
    if let Some(folder) = &*tempdir {
        return Ok(folder.clone());
    }
    let folder = pyfile::default_tempdir()?;
    *tempdir = Some(folder.clone());
    Ok(folder)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------- dates

fn datetime_of(input: &Input) -> PyResult<DateTime> {
    match to_datetime(input, &Input::None, &Input::None, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(PyError::unported("to_datetime returned text")),
    }
}

pub(crate) fn now() -> PyResult<DateTime> {
    datetime_of(&Input::None)
}

pub(crate) fn datetime_text(dt: &DateTime, as_string: &Input) -> PyResult<String> {
    match to_datetime(
        &Input::DateTime(dt.clone()),
        as_string,
        &Input::None,
        false,
        false,
    )? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(PyError::unported("to_datetime returned no text")),
    }
}

pub(crate) fn duration_of(input: &Input) -> PyResult<Duration> {
    match to_duration(input, &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(PyError::unported("to_duration returned text")),
    }
}

/// The validation of a `pydantic_extra_types.pendulum_dt.DateTime` field of a date-time:
/// `DateTime.instance(value)`.
fn datetime_field(value: &DateTime) -> PyResult<DateTime> {
    let mut dt = DateTime::instance(value, None)?;
    dt.class = DtClass::Pydantic;
    Ok(dt)
}

/// The validation of a `pydantic_extra_types.pendulum_dt.Duration` field of a duration:
/// a new `Duration` of its parts.
fn duration_field(value: &Duration) -> PyResult<Duration> {
    let z = Num::ZERO;
    let int = Num::Int;
    if value.class == DurClass::Timedelta {
        return Ok(Duration::new(
            int(value.td.days()),
            int(value.td.seconds()),
            int(value.td.microseconds()),
            z,
            z,
            z,
            z,
            0,
            0,
            DurClass::Pydantic,
        )?);
    }
    Ok(Duration::new(
        int(value.remaining_days()),
        int(value.remaining_seconds()),
        int(value.microseconds()),
        z,
        int(value.minutes()),
        int(value.hours()),
        int(value.weeks()),
        value.years(),
        value.months(),
        DurClass::Pydantic,
    )?)
}

/// `until_datetime` of a record from `cachefilestore.json`: the ISO 8601 text the store
/// writes (`YYYY-MM-DDTHH:MM:SS[.ffffff]` with `Z` or `±HH:MM`).
/// The `ValidationError` of `CacheFileRecord` for one field.
fn record_error(field: &str, kind: ErrorKind, input: Value) -> PyError {
    let error = ValidationError {
        title: "CacheFileRecord".to_owned(),
        input_type: InputType::Python,
        errors: vec![LineError::new(kind, input).with_outer(LocItem::Str(field.to_owned()))],
    };
    PyError::new("ValidationError", error.to_string())
}

/// `Optional[Duration]` of a falsy JSON value other than `None` (`Duration._validate` of
/// pydantic-extra-types: `assert isinstance(value, str)`, and `''` is no duration).
fn falsy_ttl_error(value: Value) -> PyError {
    let kind = if matches!(value, Value::Str(_)) {
        ErrorKind::custom("value_error", "value is not a valid duration")
    } else {
        ErrorKind::new(
            "assertion_error",
            vec![("error", Value::Str(String::new()))],
        )
    };
    record_error("ttl_duration", kind, value)
}

// DATE FIELDS WAITING: until_datetime: DateTime = Field(...) from any other value
// (pydantic's datetime parser, then `pendulum.parse`): eos-pydantic-time.
fn stored_datetime(value: &Value) -> PyResult<DateTime> {
    let unported = || {
        PyError::unported(format!(
            "CacheFileRecord.until_datetime from {} (DATE FIELDS WAITING)",
            value.try_repr().unwrap_or_default()
        ))
    };
    let Value::Str(text) = value else {
        return Err(unported());
    };
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = b.get(range)?;
        if part.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(part).ok()?.parse().ok()
        } else {
            None
        }
    };
    let parsed = (|| {
        if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
        let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
        let mut index = 19;
        let mut micro = 0u32;
        if b[index] == b'.' {
            let start = index + 1;
            let mut end = start;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if end == start || end - start > 6 {
                return None;
            }
            let fraction = digits(start..end)?;
            micro = fraction * 10u32.pow(u32::try_from(6 - (end - start)).ok()?);
            index = end;
        }
        let offset = match &b[index..] {
            b"Z" => None,
            [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
                let hours = digits(index + 1..index + 3)?;
                let minutes = digits(index + 4..index + 6)?;
                let _ = (h1, h2, m1, m2);
                let seconds = i64::from(hours * 3600 + minutes * 60);
                Some(if *sign == b'-' { -seconds } else { seconds })
            }
            _ => return None,
        };
        Some((year, month, day, hour, minute, second, micro, offset))
    })();
    let Some((year, month, day, hour, minute, second, micro, offset)) = parsed else {
        return Err(unported());
    };
    // pydantic's parser refuses what follows, and so does `pendulum.parse`, whose message
    // the field reports; pendulum takes minutes of an offset up to 99 and any negative
    // offset, but no positive one past 24 hours (measured, `stored records ...`).
    let unparsed = || {
        record_error(
            "until_datetime",
            ErrorKind::new(
                "value_error",
                vec![(
                    "error",
                    Value::Str(format!("Unable to parse string [{text}]")),
                )],
            ),
            value.clone(),
        )
    };
    if offset.is_some_and(|seconds| seconds > 86_400) {
        return Err(unparsed());
    }
    let tz = match offset {
        None => eos_time::tz::utc(),
        Some(seconds) => eos_time::tz::fixed(seconds, None),
    };
    let dt = DateTime::create(
        i64::from(year),
        i64::from(month),
        i64::from(day),
        i64::from(hour),
        i64::from(minute),
        i64::from(second),
        i64::from(micro),
        Some(&eos_time::tz::TzArg::Tz(tz)),
        0,
        true,
        DtClass::Pydantic,
    )
    .map_err(|_| unparsed())?;
    Ok(dt)
}

// ---------------------------------------------------------------- the record

/// `CacheFileRecord`: a cache file and how long it is valid.
// WAITING (configabc): the base is `PydanticBaseModel`; the record is never validated
// from a dict or dumped, so the port keeps it as a struct.
#[derive(Debug, Clone)]
pub struct CacheFileRecord {
    /// `cache_file`: the file object.
    pub cache_file: Arc<PyFile>,
    /// `until_datetime`: a `pydantic_extra_types` `DateTime`.
    pub until_datetime: DateTime,
    /// `ttl_duration`: a `pydantic_extra_types` `Duration`, for a file made with a ttl.
    pub ttl_duration: Option<Duration>,
}

impl CacheFileRecord {
    /// `CacheFileRecord(cache_file=..., until_datetime=..., ttl_duration=...)` with the
    /// date fields validated.
    ///
    /// # Errors
    ///
    /// The errors of `DateTime.instance` and of `Duration(...)`.
    pub fn new(
        cache_file: Arc<PyFile>,
        until_datetime: &DateTime,
        ttl_duration: Option<&Duration>,
    ) -> PyResult<Self> {
        Ok(Self {
            cache_file,
            until_datetime: datetime_field(until_datetime)?,
            ttl_duration: ttl_duration.map(duration_field).transpose()?,
        })
    }
}

// ---------------------------------------------------------------- the store

/// `threading.RLock`: a lock the thread that holds it can take again (a path hook that
/// reads `current_store()` while `create` runs).
#[derive(Debug, Default)]
struct RLock {
    owner: Mutex<(Option<ThreadId>, usize)>,
    released: Condvar,
}

/// The held [`RLock`]; dropping it releases one level.
struct RLockGuard<'a>(&'a RLock);

impl RLock {
    /// `with lock:`: waits while another thread holds the lock.
    fn acquire(&self) -> RLockGuard<'_> {
        let me = std::thread::current().id();
        let mut owner = lock(&self.owner);
        loop {
            match owner.0 {
                None => {
                    *owner = (Some(me), 1);
                    break;
                }
                Some(holder) if holder == me => {
                    owner.1 = owner.1.saturating_add(1);
                    break;
                }
                Some(_) => {
                    owner = self
                        .released
                        .wait(owner)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
        RLockGuard(self)
    }
}

impl Drop for RLockGuard<'_> {
    fn drop(&mut self) {
        let mut owner = lock(&self.0.owner);
        owner.1 = owner.1.saturating_sub(1);
        if owner.1 == 0 {
            owner.0 = None;
            drop(owner);
            self.0.released.notify_one();
        }
    }
}

/// `CacheFileStore`: the singleton; `_store` is its own (a new instance after
/// `reset_instance` starts empty), `_store_lock` the re-entrant lock around it.
///
/// Every operation holds `store_lock` as the reference holds `_store_lock`; the records
/// themselves are borrowed only while no code of another crate runs (the path hook of
/// `create` and the configuration it reads run with `store_lock` held but the records
/// free, so they can come back into the store).
#[derive(Debug, Default)]
pub struct CacheFileStore {
    store_lock: RLock,
    store: Mutex<Vec<(String, CacheFileRecord)>>,
}

impl Singleton for CacheFileStore {
    fn class_name() -> &'static str {
        "CacheFileStore"
    }
    fn blank() -> Self {
        Self::default()
    }
}

/// The validity options of `create` and `set` (`Input::None` when not given).
#[derive(Debug, Clone)]
pub struct Validity {
    /// `until_date`.
    pub until_date: Input,
    /// `until_datetime`.
    pub until_datetime: Input,
    /// `with_ttl`.
    pub with_ttl: Input,
}

impl Default for Validity {
    fn default() -> Self {
        Self {
            until_date: Input::None,
            until_datetime: Input::None,
            with_ttl: Input::None,
        }
    }
}

/// The options of `create`.
#[derive(Debug, Clone)]
pub struct CreateOptions {
    /// The validity.
    pub validity: Validity,
    /// `mode` (`"wb+"`).
    pub mode: String,
    /// `delete` (`False`): remove the file when it is closed.
    pub delete: bool,
    /// `suffix` (`None`).
    pub suffix: Option<String>,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            validity: Validity::default(),
            mode: "wb+".to_owned(),
            delete: false,
            suffix: None,
        }
    }
}

/// The filters of `get` (`Input::None` when not given).
#[derive(Debug, Clone)]
pub struct Filter {
    /// `until_date`.
    pub until_date: Input,
    /// `until_datetime`.
    pub until_datetime: Input,
    /// `at_datetime`.
    pub at_datetime: Input,
    /// `before_datetime`.
    pub before_datetime: Input,
    /// `ttl_duration`: only whether it is given counts, and its `str` in the log.
    pub ttl_duration: Input,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            until_date: Input::None,
            until_datetime: Input::None,
            at_datetime: Input::None,
            before_datetime: Input::None,
            ttl_duration: Input::None,
        }
    }
}

/// A date filter of `_search`: an argument as given or a date-time.
enum When {
    None,
    Given(Input),
    At(DateTime),
}

impl When {
    fn of(input: &Input) -> Self {
        if matches!(input, Input::None) {
            Self::None
        } else {
            Self::Given(input.clone())
        }
    }

    fn resolve(self) -> PyResult<Option<DateTime>> {
        match self {
            Self::None => Ok(None),
            Self::Given(input) => Ok(Some(datetime_of(&input)?)),
            Self::At(dt) => Ok(Some(datetime_of(&Input::DateTime(dt))?)),
        }
    }
}

fn shown(dt: Option<&DateTime>) -> PyResult<String> {
    match dt {
        None => Ok("None".to_owned()),
        Some(dt) => Ok(dt.str()?),
    }
}

/// `isinstance(error, OSError)` for the classes `pystr::os_error` gives.
fn is_os_error(error: &PyError) -> bool {
    matches!(
        error.class,
        "OSError"
            | "FileNotFoundError"
            | "PermissionError"
            | "IsADirectoryError"
            | "NotADirectoryError"
            | "FileExistsError"
            | "BlockingIOError"
            | "ChildProcessError"
            | "BrokenPipeError"
            | "ConnectionAbortedError"
            | "ConnectionRefusedError"
            | "ConnectionResetError"
            | "InterruptedError"
            | "ProcessLookupError"
            | "TimeoutError"
            | "UnsupportedOperation"
    )
}

/// `str(value)` of a value from JSON.
fn str_of(value: &Value) -> String {
    value.try_str().unwrap_or_default()
}

/// `type(value).__name__` of a value from JSON.
fn json_type(value: &Value) -> String {
    match value {
        Value::None => "NoneType".to_owned(),
        other => other.type_name(),
    }
}

/// `value[name]` of a value from JSON.
fn subscript(value: &Value, name: &str) -> PyResult<Value> {
    match value {
        Value::Dict(dict) => dict
            .get(&Value::Str(name.to_owned()))
            .cloned()
            .ok_or_else(|| PyError::key(name)),
        Value::Str(_) => Err(PyError::type_error(
            "string indices must be integers, not 'str'",
        )),
        Value::List(_) => Err(PyError::type_error(
            "list indices must be integers or slices, not str",
        )),
        other => Err(PyError::type_error(format!(
            "'{}' object is not subscriptable",
            json_type(other)
        ))),
    }
}

/// `bool(value)` of a value from JSON.
fn json_truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(Int::Small(i)) => *i != 0,
        Value::Int(Int::Big(_)) => true,
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::List(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// `"b" in value` of a value from JSON.
fn contains_b(value: &Value) -> PyResult<bool> {
    match value {
        Value::Str(s) => Ok(s.contains('b')),
        Value::List(items) => Ok(items.iter().any(|v| matches!(v, Value::Str(s) if s == "b"))),
        Value::Dict(dict) => Ok(dict.get(&Value::Str("b".to_owned())).is_some()),
        other => Err(PyError::type_error(format!(
            "argument of type '{}' is not iterable",
            json_type(other)
        ))),
    }
}

/// `float(value)` of a value from JSON.
fn float_of(value: &Value) -> PyResult<f64> {
    match value {
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Int(Int::Small(i)) =>
        {
            #[allow(clippy::cast_precision_loss)]
            Ok(*i as f64)
        }
        Value::Float(f) => Ok(*f),
        // `float(int)`: correctly rounded, `OverflowError` past the largest float.
        Value::Int(int @ Int::Big(_)) => int
            .to_f64()
            .ok_or_else(|| PyError::new("OverflowError", "int too large to convert to float")),
        Value::Str(s) => Ok(pystr::float(s)?),
        other => Err(PyError::type_error(format!(
            "float() argument must be a string or a real number, not '{}'",
            json_type(other)
        ))),
    }
}

/// `open(cache_file, mode)` of `load_store`.
fn open_stored(cache_file: &Value, binary: bool) -> PyResult<PyFile> {
    match cache_file {
        Value::Str(name) => PyFile::open_existing(Path::new(name), binary),
        Value::Int(_) | Value::Bool(_) => Err(PyError::unported(
            "a number as cache_file (Python opens that file descriptor)",
        )),
        other => Err(PyError::type_error(format!(
            "expected str, bytes or os.PathLike object, not {}",
            json_type(other)
        ))),
    }
}

impl CacheFileStore {
    /// `CacheFileStore()`: the singleton, initialized once.
    ///
    /// # Errors
    ///
    /// None for a construction without arguments.
    pub fn new(registry: &Registry) -> PyResult<Arc<Instance<Self>>> {
        let instance = registry.singleton_new::<Self>();
        if instance.is_initialized() {
            return Ok(instance);
        }
        instance.mixin_init(|_| object_init(false))?;
        Ok(instance)
    }

    fn records(&self) -> MutexGuard<'_, Vec<(String, CacheFileRecord)>> {
        lock(&self.store)
    }

    /// `_store_file()`: `config.cache.path() / "cachefilestore.json"`, or `None` (logged).
    fn store_file(registry: &Registry) -> Option<PathBuf> {
        let hook = lock(&registry.class_vars::<CachePathHook>().0).clone();
        let path = registry
            .get_config(&ConfigInit::Bool(false))
            .ok()
            .and_then(|config| hook.and_then(|hook| hook(&config).ok().flatten()));
        if let Some(path) = path {
            return Some(pyfile::pathlib_normalize(&path.join("cachefilestore.json")));
        }
        registry.log(
            Level::Error,
            "Path for cache files missing. Please configure!".to_owned(),
        );
        None
    }

    /// `_until_datetime_by_options`: `until_datetime` before `with_ttl` before
    /// `until_date`, else the end of today; the ttl for `with_ttl`.
    fn until_by_options(validity: &Validity) -> PyResult<(DateTime, Option<Duration>)> {
        if validity.until_datetime.truthy() {
            return Ok((datetime_of(&validity.until_datetime)?, None));
        }
        if validity.with_ttl.truthy() {
            let ttl = duration_of(&validity.with_ttl)?;
            let until = now()?.plus_duration(&ttl)?;
            return Ok((until, Some(ttl)));
        }
        if validity.until_date.truthy() {
            return Ok((datetime_of(&validity.until_date)?.end_of("day")?, None));
        }
        Ok((now()?.end_of("day")?, None))
    }

    /// `_generate_cache_file_key`: `sha256(key + validity)`, the validity being the ttl in
    /// words or the end in UTC.
    fn file_key(key: &str, validity: &Validity) -> PyResult<(String, DateTime, Option<Duration>)> {
        let (until, ttl) = Self::until_by_options(validity)?;
        let key_datetime = match &ttl {
            Some(ttl) if ttl.td.is_nonzero() => ttl.in_words(),
            _ => datetime_text(&until, &Input::Str("UTC".to_owned()))?,
        };
        let digest = crate::digest::sha256_hex(format!("{key}{key_datetime}").as_bytes());
        Ok((digest, until, ttl))
    }

    fn is_valid(
        record: &CacheFileRecord,
        until: Option<&DateTime>,
        at: Option<&DateTime>,
        before: Option<&DateTime>,
    ) -> PyResult<bool> {
        if let Some(until) = until
            && until.eq(&record.until_datetime)?
        {
            return Ok(true);
        }
        if let Some(at) = at
            && at.py_cmp(&record.until_datetime)? != std::cmp::Ordering::Greater
        {
            return Ok(true);
        }
        if let Some(before) = before
            && record.until_datetime.py_cmp(before)? == std::cmp::Ordering::Less
        {
            return Ok(true);
        }
        Ok(false)
    }

    /// `_search`: the first record of `key` that the filters let through, with its key.
    fn search(
        registry: &Registry,
        records: &[(String, CacheFileRecord)],
        key: &str,
        until: When,
        at: When,
        before: When,
        ttl_duration: &Input,
    ) -> PyResult<Option<(String, CacheFileRecord)>> {
        let given = |w: &When| -> PyResult<String> {
            match w {
                When::None => Ok("None".to_owned()),
                When::Given(input) => Ok(input.str()?),
                When::At(dt) => Ok(dt.str()?),
            }
        };
        let truthy = |w: &When| match w {
            When::None => false,
            When::Given(input) => input.truthy(),
            When::At(_) => true,
        };
        let (until, at, before, until_s, before_s) = if matches!(ttl_duration, Input::None) {
            let until = until.resolve()?;
            let mut at = at.resolve()?;
            let before = before.resolve()?;
            if until.is_none() && at.is_none() && before.is_none() {
                at = Some(now()?.end_of("day")?);
            }
            let (until_s, before_s) = (shown(until.as_ref())?, shown(before.as_ref())?);
            (until, at, before, until_s, before_s)
        } else {
            if truthy(&until) || truthy(&at) || truthy(&before) {
                return Err(PyError::new(
                    "NotImplementedError",
                    format!(
                        "Search with ttl_duration and datetime filter until:{}, at:{}, before:{} is not implemented",
                        given(&until)?,
                        given(&at)?,
                        given(&before)?
                    ),
                ));
            }
            // Falsy filters stay as given: shown in the log, ignored by the check.
            (None, Some(now()?), None, given(&until)?, given(&before)?)
        };
        for (file_key, record) in records {
            if !Self::is_valid(record, until.as_ref(), at.as_ref(), before.as_ref())? {
                continue;
            }
            let validity = match &record.ttl_duration {
                Some(ttl) if ttl.td.is_nonzero() => Validity {
                    with_ttl: Input::Duration(ttl.clone()),
                    ..Validity::default()
                },
                _ => Validity {
                    until_datetime: Input::DateTime(record.until_datetime.clone()),
                    ..Validity::default()
                },
            };
            let (generated, _, _) = Self::file_key(key, &validity)?;
            let ttl_text = ttl_duration.str()?;
            let hit = generated == *file_key;
            let position = record.cache_file.seek(0)?;
            let head = record.cache_file.read()?.head(10).repr()?;
            registry.log(
                Level::Debug,
                format!(
                    "Search: ttl:{ttl_text}, until:{until_s}, at:{}, before:{before_s} -> hit: {}, item: ({position}, {head})...",
                    shown(at.as_ref())?,
                    if hit { "True" } else { "False" },
                ),
            );
            if hit {
                return Ok(Some((file_key.clone(), record.clone())));
            }
        }
        Ok(None)
    }

    /// `create(key, ...)`: the file of the key and validity, a new temporary file in the
    /// store's folder (or the system's) if there is none; at position 0.
    ///
    /// # Errors
    ///
    /// The errors of the dates, of the folder (`mkdir`) and of the new file (its mode,
    /// `OSError`).
    pub fn create(
        &self,
        registry: &Registry,
        key: &str,
        options: &CreateOptions,
    ) -> PyResult<Arc<PyFile>> {
        let (file_key, until, ttl) = Self::file_key(key, &options.validity)?;
        let _held = self.store_lock.acquire();
        let existing = self
            .records()
            .iter()
            .find(|(k, _)| *k == file_key)
            .map(|(_, r)| r.cache_file.clone());
        let file = match existing {
            Some(file) => file,
            None => {
                let folder = match Self::store_file(registry) {
                    Some(store_file) => {
                        let folder = pyfile::pathlib_parent(&store_file);
                        pyfile::mkdir_parents(&folder)?;
                        folder
                    }
                    None => gettempdir(registry)?,
                };
                let file = Arc::new(PyFile::named_temporary_file(
                    &options.mode,
                    options.delete,
                    options.suffix.as_deref(),
                    &folder,
                )?);
                let record = CacheFileRecord::new(file.clone(), &until, ttl.as_ref())?;
                self.records().push((file_key, record));
                file
            }
        };
        file.seek(0)?;
        Ok(file)
    }

    /// `set(key, file_obj, ...)`: stores a file object under the key and validity.
    ///
    /// # Errors
    ///
    /// `ValueError: Key already in store: `<key>`.` unless the entry has a ttl and is
    /// expired; the errors of the dates.
    pub fn set(
        &self,
        registry: &Registry,
        key: &str,
        file: Arc<PyFile>,
        validity: &Validity,
    ) -> PyResult<()> {
        let (file_key, until, ttl) = Self::file_key(key, validity)?;
        let _held = self.store_lock.acquire();
        let mut records = self.records();
        if let Some(index) = records.iter().position(|(k, _)| *k == file_key) {
            let has_ttl = ttl.as_ref().is_some_and(|t| t.td.is_nonzero());
            let expired = has_ttl
                && compare_datetimes(&records[index].1.until_datetime, &now()?, &Input::None)?.lt();
            if !expired {
                return Err(PyError::value(format!("Key already in store: `{key}`.")));
            }
            // `self.delete(key=cache_file_key)`: the hashed key, which is never found.
            let before = Self::delete_cutoff(&Input::None, &Input::None, &Input::None)?;
            Self::delete_locked(registry, &mut records, &file_key, &Input::None, before)?;
        }
        let record = CacheFileRecord::new(file, &until, ttl.as_ref())?;
        match records.iter().position(|(k, _)| *k == file_key) {
            Some(index) => records[index].1 = record,
            None => records.push((file_key, record)),
        }
        Ok(())
    }

    /// `get(key, ...)`: the file of the first record the filters let through. The search
    /// reads every candidate for its log line, so the file is returned at its end.
    ///
    /// # Errors
    ///
    /// The errors of the dates, `NotImplementedError` for `ttl_duration` with a date
    /// filter, the errors of `seek` and `read` of a candidate.
    pub fn get(
        &self,
        registry: &Registry,
        key: &str,
        filter: &Filter,
    ) -> PyResult<Option<Arc<PyFile>>> {
        let until = if filter.until_datetime.truthy() || filter.until_date.truthy() {
            let validity = Validity {
                until_datetime: filter.until_datetime.clone(),
                until_date: filter.until_date.clone(),
                ..Validity::default()
            };
            When::At(Self::until_by_options(&validity)?.0)
        } else {
            When::of(&filter.until_datetime)
        };
        let _held = self.store_lock.acquire();
        let records = self.records();
        let found = Self::search(
            registry,
            &records,
            key,
            until,
            When::of(&filter.at_datetime),
            When::of(&filter.before_datetime),
            &filter.ttl_duration,
        )?;
        Ok(found.map(|(_, record)| record.cache_file))
    }

    /// The cutoff of `delete`, computed before the lock as the reference does.
    fn delete_cutoff(
        until_date: &Input,
        until_datetime: &Input,
        before_datetime: &Input,
    ) -> PyResult<DateTime> {
        Ok(if until_datetime.truthy() || until_date.truthy() {
            // `until_datetime = self._until_datetime_by_options(...)`: a tuple, which
            // `to_datetime` in `_search` refuses.
            let validity = Validity {
                until_datetime: until_datetime.clone(),
                until_date: until_date.clone(),
                ..Validity::default()
            };
            let (until, _) = Self::until_by_options(&validity)?;
            let tuple = Input::Tuple(vec![Input::DateTime(until), Input::None]);
            datetime_of(&tuple)?;
            return Err(PyError::unported("to_datetime of a tuple returned"));
        } else if before_datetime.truthy() {
            datetime_of(before_datetime)?
        } else {
            now()?
                .add(&Units {
                    days: Num::Int(1),
                    ..Units::default()
                })?
                .start_of("day")?
        })
    }

    /// The search and removal of `delete` under the lock, with the cutoff `before`.
    fn delete_locked(
        registry: &Registry,
        records: &mut Vec<(String, CacheFileRecord)>,
        key: &str,
        until_datetime: &Input,
        before: DateTime,
    ) -> PyResult<()> {
        let found = Self::search(
            registry,
            records,
            key,
            When::of(until_datetime),
            When::None,
            When::At(before),
            &Input::None,
        )?;
        let Some((file_key, record)) = found else {
            return Ok(());
        };
        let Some(path) = record.cache_file.name().map(Path::to_path_buf) else {
            registry.log(
                Level::Warning,
                format!(
                    "The cache file with key '{file_key}' is an in memory file object. Will only delete store entry but not file."
                ),
            );
            records.retain(|(k, _)| *k != file_key);
            return Ok(());
        };
        records.retain(|(k, _)| *k != file_key);
        let shown = pyfile::fsdecode(path.as_os_str());
        if let Err(e) = record.cache_file.close() {
            if !is_os_error(&e) {
                return Err(e);
            }
            registry.log(
                Level::Error,
                format!("Error closing cache file {shown}: {}", e.message),
            );
        }
        if !shown.is_empty() && pyfile::os_path_exists(&path) {
            match std::fs::remove_file(&path) {
                Ok(()) => registry.log(Level::Debug, format!("Deleted cache file: {shown}")),
                Err(e) => registry.log(
                    Level::Error,
                    format!(
                        "Error deleting cache file {shown}: {}",
                        pyfile::os_error(&e, &path).message
                    ),
                ),
            }
        }
        Ok(())
    }

    /// `delete(key, ...)`: closes and removes the file of the first record the filter
    /// lets through (valid before tomorrow by default).
    ///
    /// # Errors
    ///
    /// `ValueError: Unsupported date input type: <class 'tuple'>` whenever `until_date`
    /// or `until_datetime` is given (the reference passes a tuple on); the errors of the
    /// dates and of the search.
    pub fn delete(
        &self,
        registry: &Registry,
        key: &str,
        until_date: &Input,
        until_datetime: &Input,
        before_datetime: &Input,
    ) -> PyResult<()> {
        let before = Self::delete_cutoff(until_date, until_datetime, before_datetime)?;
        let _held = self.store_lock.acquire();
        let mut records = self.records();
        Self::delete_locked(registry, &mut records, key, until_datetime, before)
    }

    /// `clear(clear_all, before_datetime)`: removes all records, or those valid only
    /// before `before_datetime` (the start of today by default), with their files.
    ///
    /// # Errors
    ///
    /// The errors of the dates; errors of the files are logged.
    pub fn clear(
        &self,
        registry: &Registry,
        clear_all: bool,
        before_datetime: &Input,
    ) -> PyResult<()> {
        if clear_all {
            crate::cache_in_file::clear_key_context_states(registry);
        }
        let before = if clear_all {
            None
        } else if matches!(before_datetime, Input::None) {
            Some(now()?.start_of("day")?)
        } else {
            Some(datetime_of(before_datetime)?)
        };
        let _held = self.store_lock.acquire();
        let mut records = self.records();
        let mut delete_keys = Vec::new();
        for (file_key, record) in records.iter() {
            let clear_file = match &before {
                None => true,
                Some(before) => {
                    compare_datetimes(&record.until_datetime, before, &Input::None)?.lt()
                }
            };
            if !clear_file {
                continue;
            }
            delete_keys.push(file_key.clone());
            let Some(path) = record.cache_file.name().map(Path::to_path_buf) else {
                registry.log(
                    Level::Warning,
                    format!(
                        "The cache file with key '{file_key}' is an in memory file object. Will only delete store entry but not file."
                    ),
                );
                continue;
            };
            let shown = pyfile::fsdecode(path.as_os_str());
            if let Err(e) = record.cache_file.close() {
                if !is_os_error(&e) {
                    return Err(e);
                }
                registry.log(
                    Level::Error,
                    format!("Error closing cache file {shown}: {}", e.message),
                );
            }
            if !pyfile::os_path_exists(&path) {
                registry.log(
                    Level::Debug,
                    format!("The cache file '{shown}' was already deleted."),
                );
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => registry.log(Level::Debug, format!("Deleted cache file: {shown}")),
                Err(e) => registry.log(
                    Level::Error,
                    format!(
                        "Error deleting cache file {shown}: {}",
                        pyfile::os_error(&e, &path).message
                    ),
                ),
            }
        }
        records.retain(|(k, _)| !delete_keys.contains(k));
        Ok(())
    }

    fn current_locked(records: &[(String, CacheFileRecord)]) -> PyResult<Value> {
        let mut out = Dict::new();
        for (key, record) in records {
            let ttl = match &record.ttl_duration {
                Some(ttl) if ttl.td.is_nonzero() => Value::Float(ttl.total_seconds()),
                Some(_) => {
                    return Err(PyError::unported(
                        "a ttl_duration of zero in current_store (Python returns the Duration, which save_store cannot write)",
                    ));
                }
                None => Value::None,
            };
            let name = match record.cache_file.name() {
                None => Value::None,
                Some(path) => match path.to_str() {
                    Some(text) => Value::Str(text.to_owned()),
                    None => {
                        return Err(PyError::unported(
                            "a cache file name that is not UTF-8 in current_store",
                        ));
                    }
                },
            };
            let mode = record.cache_file.mode()?;
            let until = datetime_text(&record.until_datetime, &Input::Bool(true))?;
            let mut entry = Dict::new();
            entry.insert(Value::Str("cache_file".to_owned()), name);
            entry.insert(Value::Str("mode".to_owned()), Value::Str(mode));
            entry.insert(Value::Str("until_datetime".to_owned()), Value::Str(until));
            entry.insert(Value::Str("ttl_duration".to_owned()), ttl);
            out.insert(Value::Str(key.clone()), Value::Dict(entry));
        }
        Ok(Value::Dict(out))
    }

    /// `list(store._store.keys())`: the hashed keys in their order.
    #[must_use]
    pub fn keys(&self) -> Vec<String> {
        let _held = self.store_lock.acquire();
        self.records().iter().map(|(key, _)| key.clone()).collect()
    }

    /// The files of the records in their order (`record.cache_file`).
    #[must_use]
    pub fn files(&self) -> Vec<Arc<PyFile>> {
        let _held = self.store_lock.acquire();
        self.records()
            .iter()
            .map(|(_, record)| record.cache_file.clone())
            .collect()
    }

    /// `current_store()`: the records by key as `cache_file` (name or `None`), `mode`,
    /// `until_datetime` (text in the local zone) and `ttl_duration` (seconds or `None`).
    ///
    /// # Errors
    ///
    /// `AttributeError` for an in-memory file (it has no `mode`); `Unported` for a zero
    /// ttl or a name that is not UTF-8.
    pub fn current_store(&self) -> PyResult<Value> {
        let _held = self.store_lock.acquire();
        Self::current_locked(&self.records())
    }

    /// `save_store()`: writes [`current_store`](Self::current_store) as JSON with an
    /// indent of 4 to `cachefilestore.json`; `{}` without a folder.
    ///
    /// # Errors
    ///
    /// The errors of the folder, of `current_store` and of opening the file.
    pub fn save_store(&self, registry: &Registry) -> PyResult<Value> {
        let Some(store_file) = Self::store_file(registry) else {
            return Ok(Value::Dict(Dict::new()));
        };
        let _held = self.store_lock.acquire();
        let records = self.records();
        pyfile::mkdir_parents(&pyfile::pathlib_parent(&store_file))?;
        let current = Self::current_locked(&records)?;
        let mut file =
            std::fs::File::create(&store_file).map_err(|e| pyfile::os_error(&e, &store_file))?;
        let options = DumpsOptions {
            indent: Some(Indent::Width(4)),
            ..DumpsOptions::default()
        };
        match pyjson::dumps(&current, &options) {
            Ok(text) => {
                use std::io::Write;
                file.write_all(text.as_bytes())
                    .map_err(|e| pyfile::os_error(&e, &store_file))?;
            }
            Err(e) => registry.log(Level::Error, format!("Error saving cache file store: {e}")),
        }
        Ok(current)
    }

    /// `load_store()`: adds the records of `cachefilestore.json` whose keys are not in the
    /// store; returns them as they were in the file.
    ///
    /// # Errors
    ///
    /// The errors of `exists`, of opening and removing the file; the errors of records of
    /// other shapes (see `rust/PORTING.md`).
    pub fn load_store(&self, registry: &Registry) -> PyResult<Value> {
        let Some(store_file) = Self::store_file(registry) else {
            return Ok(Value::Dict(Dict::new()));
        };
        let _held = self.store_lock.acquire();
        let mut records = self.records();
        let mut loaded = Dict::new();
        if !pyfile::path_exists(&store_file)? {
            return Ok(Value::Dict(loaded));
        }
        let shown = pyfile::fsdecode(store_file.as_os_str());
        let data = {
            let file =
                std::fs::File::open(&store_file).map_err(|e| pyfile::os_error(&e, &store_file))?;
            let meta = file
                .metadata()
                .map_err(|e| pyfile::os_error(&e, &store_file))?;
            if meta.is_dir() {
                return Err(pyfile::os_error(
                    &std::io::Error::from_raw_os_error(21),
                    &store_file,
                ));
            }
            let mut data = Vec::new();
            use std::io::Read;
            let read = (&file).read_to_end(&mut data);
            read.map(|_| data)
                .map_err(|e| pyfile::os_error(&e, &store_file))
        };
        let parsed = data.and_then(|data| {
            let text = pystr::decode_utf8(&data)?;
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            pyjson::loads(&text)
        });
        let to_load = match parsed {
            Ok(value) => value,
            Err(e) => {
                registry.log(
                    Level::Error,
                    format!(
                        "Error loading cache file store: {}\nDeleting the store file {shown}.",
                        e.message
                    ),
                );
                std::fs::remove_file(&store_file).map_err(|e| pyfile::os_error(&e, &store_file))?;
                return Ok(Value::Dict(loaded));
            }
        };
        let Value::Dict(to_load) = to_load else {
            return Err(PyError::attribute(format!(
                "'{}' object has no attribute 'items'",
                json_type(&to_load)
            )));
        };
        for (key, record) in to_load.iter() {
            if matches!(record, Value::None) {
                continue;
            }
            let Value::Str(key_text) = key else {
                continue;
            };
            if records.iter().any(|(k, _)| k == key_text) {
                continue;
            }
            let opened = subscript(record, "cache_file").and_then(|cache_file| {
                let binary = contains_b(&subscript(record, "mode")?)?;
                open_stored(&cache_file, binary)
            });
            let file = match opened {
                Ok(file) => Arc::new(file),
                Err(e) => {
                    let cache_file = subscript(record, "cache_file")?;
                    registry.log(
                        Level::Warning,
                        format!(
                            "Can not open cache file '{}': {}",
                            str_of(&cache_file),
                            e.message
                        ),
                    );
                    continue;
                }
            };
            let ttl_value = subscript(record, "ttl_duration")?;
            let ttl = if json_truthy(&ttl_value) {
                Some(duration_of(&Input::Float(float_of(&ttl_value)?))?)
            } else {
                None
            };
            let until = stored_datetime(&subscript(record, "until_datetime")?)?;
            if ttl.is_none() && !matches!(ttl_value, Value::None) {
                return Err(falsy_ttl_error(ttl_value));
            }
            let entry = CacheFileRecord {
                cache_file: file.clone(),
                until_datetime: until,
                ttl_duration: ttl.as_ref().map(duration_field).transpose()?,
            };
            records.push((key_text.clone(), entry));
            file.seek(0)?;
            loaded.insert(key.clone(), record.clone());
        }
        Ok(Value::Dict(loaded))
    }
}

/// `cache_clear(clear_all)`: everything, or the records valid only before now.
///
/// # Errors
///
/// The errors of [`CacheFileStore::clear`].
pub fn cache_clear(registry: &Registry, clear_all: bool) -> PyResult<()> {
    let store = CacheFileStore::new(registry)?;
    if clear_all {
        store.clear(registry, true, &Input::None)
    } else {
        let now = now()?;
        store.clear(registry, false, &Input::DateTime(now))
    }
}

/// `cache_load()`.
///
/// # Errors
///
/// The errors of [`CacheFileStore::load_store`].
pub fn cache_load(registry: &Registry) -> PyResult<Value> {
    CacheFileStore::new(registry)?.load_store(registry)
}

/// `cache_save()`.
///
/// # Errors
///
/// The errors of [`CacheFileStore::save_store`].
pub fn cache_save(registry: &Registry) -> PyResult<Value> {
    CacheFileStore::new(registry)?.save_store(registry)
}
