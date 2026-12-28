//! `DatabaseBackendABC` of `core/databaseabc.py` and the `NoDB` backend of
//! `core/database.py`: the synchronous interface of a storage backend, the key bounds
//! and statistics it works with, and the settings it reads.

use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use eos_core::pathlib::{self, Fs, PyPath};

use crate::compression;
use crate::error::{DbError, DbResult};
use crate::timestamp::Timestamp;

/// `DATABASE_METADATA_KEY`.
pub const DATABASE_METADATA_KEY: &[u8] = b"__metadata__";

/// Maximum bytes read for one stored record or metadata dict by a sequence.
pub const MAX_RECORD_BYTES: usize = 1 << 20;

/// A bound of `iterate_records` and `count_records`.
///
/// The mixin passes bytes, and in `_extend_boundaries` the sentinel strings
/// `UNBOUND_START` and `UNBOUND_END` themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyBound {
    /// A key.
    Key(Vec<u8>),
    /// A sentinel string, compared as Python compares it.
    Sentinel(Timestamp),
}

impl KeyBound {
    /// A bound of a key.
    pub fn key(key: &[u8]) -> Self {
        Self::Key(key.to_vec())
    }
}

/// `(min_key, max_key)` of `get_key_range`.
pub type KeyRange = (Option<Vec<u8>>, Option<Vec<u8>>);

/// A page of [`DatabaseBackend::record_page`]: keys and values, `None` for a value that
/// cannot be read (no blob, or larger than [`MAX_RECORD_BYTES`]).
pub type RecordPage = Vec<(Vec<u8>, Option<Vec<u8>>)>;

/// A value of a statistics dict (`get_backend_stats`, `db_get_stats`).
#[derive(Debug, Clone, PartialEq)]
pub enum Stat {
    /// `None`.
    None,
    /// `bool`.
    Bool(bool),
    /// `int`.
    Int(i64),
    /// `float`.
    Float(f64),
    /// `str`.
    Str(String),
    /// A nested `dict`, in insertion order.
    Map(Vec<(String, Stat)>),
}

impl Stat {
    /// `Stat::Str` of a text.
    pub fn str(text: impl Into<String>) -> Self {
        Self::Str(text.into())
    }

    /// `Stat::Int` of an optional int, `None` for `None`.
    pub fn opt_int(value: Option<i64>) -> Self {
        value.map_or(Self::None, Self::Int)
    }
}

/// A statistics dict in insertion order.
pub type Stats = Vec<(String, Stat)>;

/// `dict.update` of a statistics dict: a key that is there keeps its place.
pub fn update_stats(stats: &mut Stats, other: Stats) {
    for (key, value) in other {
        match stats.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => stats.push((key, value)),
        }
    }
}

/// The fields of `config.database` (`DatabaseCommonSettings`) the database code reads.
// WAITING (eos-cache): `ConfigMixin` gives the configuration; until then the caller
// passes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseConfig {
    /// `provider`.
    pub provider: Option<String>,
    /// `compression_level`.
    pub compression_level: i64,
    /// `initial_load_window_h`.
    pub initial_load_window_h: Option<i64>,
    /// `keep_duration_h`.
    pub keep_duration_h: Option<i64>,
    /// `autosave_interval_sec`.
    pub autosave_interval_sec: Option<i64>,
    /// `compaction_interval_sec`.
    pub compaction_interval_sec: Option<i64>,
    /// `batch_size`.
    pub batch_size: i64,
}

impl Default for DatabaseConfig {
    /// The defaults of `DatabaseCommonSettings`.
    fn default() -> Self {
        Self {
            provider: None,
            compression_level: 9,
            initial_load_window_h: None,
            keep_duration_h: None,
            autosave_interval_sec: Some(10),
            compaction_interval_sec: Some(3600),
            batch_size: 100,
        }
    }
}

/// What a backend reads from the configuration: `config.general.data_folder_path` and
/// `config.database.compression_level`.
// WAITING (eos-cache): `ConfigMixin` gives the configuration; until then the backend
// holds these values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendConfig {
    /// `config.general.data_folder_path`.
    pub data_folder_path: PathBuf,
    /// `config.database.compression_level`.
    pub compression_level: i64,
}

/// `DatabaseBackendABC`: a synchronous storage backend.
///
/// Every operation takes an optional namespace; `None` is the default namespace.
pub trait DatabaseBackend {
    /// `self.__class__.__name__`.
    fn class_name(&self) -> &'static str;

    /// `provider_id()`.
    fn provider_id(&self) -> &'static str;

    /// What the backend reads from the configuration.
    fn backend_config(&self) -> &BackendConfig;

    /// `is_open`.
    fn is_open(&self) -> bool;

    /// `storage_path`: `data_folder_path / "db" / class name in lower case`.
    fn storage_path(&self) -> PathBuf {
        PathBuf::from(self.storage_py_path().as_os_str())
    }

    /// `storage_path` as `pathlib` normalizes it (`str(storage_path)`).
    fn storage_py_path(&self) -> PyPath {
        PyPath::new(
            self.backend_config()
                .data_folder_path
                .as_os_str()
                .as_bytes(),
        )
        .join("db")
        .join(self.class_name().to_lowercase())
    }

    /// `compression_level`.
    fn compression_level(&self) -> i64 {
        self.backend_config().compression_level
    }

    /// `compression`: `compression_level > 0`.
    fn compression(&self) -> bool {
        self.compression_level() > 0
    }

    /// `open(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn open(&mut self, namespace: Option<&str>) -> DbResult<()>;

    /// `close()`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn close(&mut self) -> DbResult<()>;

    /// `flush(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn flush(&mut self, namespace: Option<&str>) -> DbResult<()>;

    /// `set_metadata(metadata, namespace=...)`; `None` deletes the metadata.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()>;

    /// `get_metadata(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>>;

    /// `save_records(records, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64>;

    /// `delete_records(keys, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64>;

    /// `list(iterate_records(start_key, end_key, namespace=..., reverse=...))`, as the
    /// `Database` wrapper materializes it.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>>;

    /// One page of time-series records in key order, keyed by 16-byte UTC timestamps.
    ///
    /// # Errors
    /// The backend error or a record larger than [`MAX_RECORD_BYTES`].
    fn record_page(
        &mut self,
        _start: Option<&KeyBound>,
        _end: Option<&KeyBound>,
        _namespace: &str,
        _reverse: bool,
        _limit: usize,
    ) -> DbResult<RecordPage> {
        Err(DbError::unsupported("paged reads on this backend"))
    }

    /// `count_records(start_key, end_key, namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64>;

    /// `get_key_range(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange>;

    /// `get_backend_stats(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats>;

    /// `serialize_data(data)`: gzip at `compression_level` if compression is on, with
    /// the time of the clock of `eos-time` as gzip `mtime` (`time.time()`).
    ///
    /// # Errors
    ///
    /// The errors of `gzip.compress`.
    fn serialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        if self.compression() {
            let mtime = clock_seconds();
            return compression::gzip_compress(data, self.compression_level(), mtime);
        }
        Ok(data.to_vec())
    }

    /// `deserialize_data(data)`.
    ///
    /// # Errors
    ///
    /// The errors of `gzip.decompress` other than `BadGzipFile`.
    fn deserialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        compression::deserialize_data(data)
    }
}

/// The most missing folders [`mkdir_parents`] creates. `Path.mkdir` recurses once per
/// missing folder: called at the top of a script, Python creates up to 990 of them and
/// raises `RecursionError` from 991 to 1000 on; below a deeper caller it fails earlier.
pub const MKDIR_MAX_MISSING: usize = 900;

/// `path.mkdir(parents=True, exist_ok=True)` of `pathlib` (CPython 3.13), without
/// recursion: the missing folders are created from the outermost one inward.
///
/// `os.mkdir` of a folder whose parent is missing raises `FileNotFoundError`; the
/// parent is then made the same way and the folder made again, without `parents`
/// (a `FileNotFoundError` there is raised). Any other `OSError` is ignored when the
/// folder is there afterwards (`is_dir()`), as `exist_ok` asks.
///
/// # Errors
///
/// `ValueError` for a name with a NUL byte; the `OSError` of `os.mkdir` with the name
/// of the folder it was for; the errors of `is_dir()`; a refusal for more than
/// [`MKDIR_MAX_MISSING`] missing folders.
pub fn mkdir_parents(fs: &Fs, path: &PyPath) -> DbResult<()> {
    if path.as_bytes().contains(&0) {
        return Err(DbError::value("mkdir: embedded null character in path"));
    }
    // The folders whose `os.mkdir` met a missing parent, innermost first.
    let mut pending: Vec<PyPath> = Vec::new();
    let mut current = path.clone();
    loop {
        match std::fs::create_dir(fs.os_path(&current)) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = current.parent();
                if parent == current {
                    return Err(pathlib::os_error(&error, current.as_bytes()).into());
                }
                // `current` and its parent are missing.
                if pending.len() + 2 > MKDIR_MAX_MISSING {
                    return Err(DbError::unsupported(format!(
                        "Path.mkdir of more than {MKDIR_MAX_MISSING} missing folders, where \
                         Python's recursion fails at a depth that its caller decides"
                    )));
                }
                pending.push(std::mem::replace(&mut current, parent));
            }
            Err(error) => {
                if !fs.is_dir(&current)? {
                    return Err(pathlib::os_error(&error, current.as_bytes()).into());
                }
                break;
            }
        }
    }
    while let Some(folder) = pending.pop() {
        if let Err(error) = std::fs::create_dir(fs.os_path(&folder))
            && (error.kind() == std::io::ErrorKind::NotFound || !fs.is_dir(&folder)?)
        {
            return Err(pathlib::os_error(&error, folder.as_bytes()).into());
        }
    }
    Ok(())
}

/// `time.time()` on the clock of `eos-time`.
#[allow(clippy::cast_precision_loss)]
pub fn clock_seconds() -> f64 {
    eos_time::context::now_us() as f64 / 1e6
}

/// `NoDB`: a backend that stores nothing.
#[derive(Debug, Clone)]
pub struct NoDb {
    /// What the backend reads from the configuration (only by the base class; `NoDB`
    /// overrides every property that reads it).
    pub config: BackendConfig,
    /// `default_namespace`.
    pub default_namespace: Option<String>,
}

impl NoDb {
    /// `NoDB()`.
    pub fn new(config: BackendConfig) -> Self {
        Self {
            config,
            default_namespace: None,
        }
    }
}

impl DatabaseBackend for NoDb {
    fn class_name(&self) -> &'static str {
        "NoDB"
    }

    fn provider_id(&self) -> &'static str {
        "NoDB"
    }

    fn backend_config(&self) -> &BackendConfig {
        &self.config
    }

    /// Always `False`.
    fn is_open(&self) -> bool {
        false
    }

    /// `Path("/dev/null")`.
    fn storage_path(&self) -> PathBuf {
        PathBuf::from("/dev/null")
    }

    fn compression_level(&self) -> i64 {
        0
    }

    fn compression(&self) -> bool {
        false
    }

    fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        self.default_namespace = namespace.map(str::to_owned);
        Ok(())
    }

    fn close(&mut self) -> DbResult<()> {
        Ok(())
    }

    fn flush(&mut self, _namespace: Option<&str>) -> DbResult<()> {
        Ok(())
    }

    fn set_metadata(&mut self, _metadata: Option<&[u8]>, _namespace: Option<&str>) -> DbResult<()> {
        Ok(())
    }

    fn get_metadata(&mut self, _namespace: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        Ok(None)
    }

    fn save_records(
        &mut self,
        _records: &[(Vec<u8>, Vec<u8>)],
        _namespace: Option<&str>,
    ) -> DbResult<i64> {
        Ok(0)
    }

    fn delete_records(&mut self, _keys: &[Vec<u8>], _namespace: Option<&str>) -> DbResult<i64> {
        Ok(0)
    }

    fn iterate_records(
        &mut self,
        _start_key: Option<&KeyBound>,
        _end_key: Option<&KeyBound>,
        _namespace: Option<&str>,
        _reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(Vec::new())
    }

    fn count_records(
        &mut self,
        _start_key: Option<&KeyBound>,
        _end_key: Option<&KeyBound>,
        _namespace: Option<&str>,
    ) -> DbResult<i64> {
        Ok(0)
    }

    fn get_key_range(&mut self, _namespace: Option<&str>) -> DbResult<KeyRange> {
        Ok((None, None))
    }

    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        Ok(vec![
            ("backend".to_owned(), Stat::str("none")),
            (
                "namespace".to_owned(),
                namespace.map_or(Stat::None, Stat::str),
            ),
            ("persistent".to_owned(), Stat::Bool(false)),
            ("records".to_owned(), Stat::Int(0)),
        ])
    }
}
