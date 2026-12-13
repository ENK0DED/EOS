//! `Database` of `core/database.py`: the database of EOS. On every call it switches
//! to the backend of `config.database.provider`, opens it and hands the call to it.
//!
//! **`asyncio`.** Python's `Database` is asynchronous. Each call takes a per-loop
//! `asyncio.Lock`, runs the backend's `open` and the backend method in worker threads
//! (`asyncio.to_thread`), and lists the records of `iterate_records` in that thread.
//! The threads only move blocking work out of the event loop; the lock lets one call
//! run at a time. The port is synchronous, and `&mut self` serializes the calls as the
//! lock does. Within a call the order of effects is kept: the switch (the old backend
//! closed after the new one is made), then `open`, then the method.
//!
//! **Singletons.** The backends are `SingletonMixin` singletons whose `__init__` runs
//! on every `LMDBDatabase()` call and resets their state without closing anything.
//! A backend is always closed before `Database` switches away from it, so the
//! re-initialized singleton is as good as new; the port makes a new one.
//!
//! `Database.reset_instance()` closes the class attribute `Database._db`, a `NoDB`,
//! not the backend of the instance. A second `Database()` sets `self._db = NoDB()`
//! without closing it either. In Python the old backend stays open until the next
//! `LMDBDatabase()` or `SQLiteDatabase()` resets it; its environment or connection is
//! then closed when it is freed, without `sync` (`NOSYNC` in any case) or `commit`
//! (autocommit). [`Database::reset_instance`] drops it at once. The files are the same
//! either way.

use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use eos_core::pathlib::PyPath;

use crate::backend::{
    BackendConfig, DatabaseBackend, DatabaseConfig, KeyBound, KeyRange, NoDb, Stats,
};
use crate::compression;
use crate::error::{DbError, DbResult};
use crate::lmdbdb::LmdbDatabase;
use crate::records::Storage;
use crate::sqlitedb::SqliteDatabase;

/// The backend in use (`Database._db`).
#[derive(Debug)]
pub enum Backend {
    /// `NoDB`.
    NoDb(NoDb),
    /// `LMDBDatabase`.
    Lmdb(LmdbDatabase),
    /// `SQLiteDatabase`.
    Sqlite(SqliteDatabase),
}

impl Backend {
    /// A new backend of a provider: `None` and `"NoDB"` give `NoDB`.
    ///
    /// # Errors
    ///
    /// `RuntimeError("Invalid database provider '...'")` for any other provider.
    fn of_provider(provider: Option<&str>, config: BackendConfig) -> DbResult<Self> {
        match provider {
            None | Some("NoDB") => Ok(Self::NoDb(NoDb::new(config))),
            Some("LMDB") => Ok(Self::Lmdb(LmdbDatabase::new(config))),
            Some("SQLite") => Ok(Self::Sqlite(SqliteDatabase::new(config))),
            Some(other) => Err(DbError::runtime(format!(
                "Invalid database provider '{other}'"
            ))),
        }
    }

    /// The backend as a trait object.
    pub fn get(&self) -> &dyn DatabaseBackend {
        match self {
            Self::NoDb(backend) => backend,
            Self::Lmdb(backend) => backend,
            Self::Sqlite(backend) => backend,
        }
    }

    /// The backend as a mutable trait object.
    pub fn get_mut(&mut self) -> &mut dyn DatabaseBackend {
        match self {
            Self::NoDb(backend) => backend,
            Self::Lmdb(backend) => backend,
            Self::Sqlite(backend) => backend,
        }
    }

    /// Gives the backend the configuration of now: Python's backends read it on
    /// every access.
    fn set_config(&mut self, config: BackendConfig) {
        match self {
            Self::NoDb(backend) => backend.config = config,
            Self::Lmdb(backend) => backend.config = config,
            Self::Sqlite(backend) => backend.config = config,
        }
    }
}

/// The configuration `Database` and its backends read.
// WAITING (eos-cache): `ConfigMixin` gives `config.database` and
// `config.general.data_folder_path`; until then the caller sets them here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseEnv {
    /// `config.general.data_folder_path`.
    pub data_folder_path: PathBuf,
    /// `config.database`.
    pub database: DatabaseConfig,
}

impl DatabaseEnv {
    /// What a backend reads of it.
    fn backend_config(&self) -> BackendConfig {
        BackendConfig {
            data_folder_path: self.data_folder_path.clone(),
            compression_level: self.database.compression_level,
        }
    }
}

/// `Database`.
// WAITING (eos-cache): `Database` is a `SingletonMixin` singleton (`get_database()`);
// until then the caller holds the one instance.
#[derive(Debug)]
pub struct Database {
    /// The configuration; change it between calls as Python's configuration changes.
    pub config: DatabaseEnv,
    /// `_db`.
    db: Backend,
}

impl Database {
    /// `Database()`: the backend is `NoDB()` until the first call.
    pub fn new(config: DatabaseEnv) -> Self {
        let db = Backend::NoDb(NoDb::new(config.backend_config()));
        Self { config, db }
    }

    /// The backend in use, with the configuration of now, for what `Database` does
    /// not wrap (`vacuum` of SQLite, `compact` of LMDB).
    pub fn backend_mut(&mut self) -> &mut Backend {
        self.db.set_config(self.config.backend_config());
        &mut self.db
    }

    /// `Database.reset_instance()` followed by `Database()`: the backend is `NoDB()`
    /// again. The backend before is dropped without `close()` (see the module
    /// documentation).
    pub fn reset_instance(&mut self) {
        self.db = Backend::NoDb(NoDb::new(self.config.backend_config()));
    }

    /// `_ensure_open(namespace=...)`: switches to the backend of the configured
    /// provider (closing the one before if it is open), opens the backend if it is
    /// not open, and has it prepare the namespace if one is given.
    ///
    /// # Errors
    ///
    /// `RuntimeError("Invalid database provider '...'")`; the errors of `close` and
    /// `open`.
    fn ensure_open_backend(
        &mut self,
        namespace: Option<&str>,
    ) -> DbResult<&mut dyn DatabaseBackend> {
        let config = self.config.backend_config();
        self.db.set_config(config.clone());
        let provider = self.config.database.provider.as_deref();
        if provider != Some(self.db.get().provider_id()) {
            let database = Backend::of_provider(provider, config)?;
            if self.db.get().is_open() {
                self.db.get_mut().close()?;
            }
            self.db = database;
        }
        let backend = self.db.get_mut();
        if !backend.is_open() || namespace.is_some() {
            backend.open(namespace)?;
        }
        Ok(backend)
    }

    /// `await ensure_open(namespace=...)`: the backend, switched to and open.
    ///
    /// # Errors
    ///
    /// As [`Database::open`].
    pub fn ensure_open(&mut self, namespace: Option<&str>) -> DbResult<&mut Backend> {
        self.ensure_open_backend(namespace)?;
        Ok(&mut self.db)
    }

    /// `provider_id()` of the backend in use.
    pub fn provider_id(&self) -> &'static str {
        self.db.get().provider_id()
    }

    /// `is_open` of the backend in use.
    pub fn is_open(&self) -> bool {
        self.db.get().is_open()
    }

    /// `str(storage_path)` of the backend in use, from the configuration of now.
    pub fn storage_path_text(&self) -> String {
        match &self.db {
            Backend::NoDb(_) => "/dev/null".to_owned(),
            backend => PyPath::new(self.config.data_folder_path.as_os_str().as_bytes())
                .join("db")
                .join(backend.get().class_name().to_lowercase())
                .text(),
        }
    }

    /// `compression_level` of the backend in use: `0` for `NoDB`, else
    /// `config.database.compression_level`.
    pub fn compression_level(&self) -> i64 {
        match self.db {
            Backend::NoDb(_) => 0,
            _ => self.config.database.compression_level,
        }
    }

    /// `compression`: `compression_level > 0` of the backend in use.
    pub fn compression(&self) -> bool {
        self.compression_level() > 0
    }

    /// `await open(namespace=...)`.
    ///
    /// # Errors
    ///
    /// `RuntimeError` of an invalid provider; the errors of the backends.
    pub fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        self.ensure_open_backend(namespace).map(|_| ())
    }

    /// `await close()`: closes the backend in use if it is open; no switch.
    ///
    /// # Errors
    ///
    /// The error of `close`.
    pub fn close(&mut self) -> DbResult<()> {
        let backend = self.backend_mut().get_mut();
        if backend.is_open() {
            backend.close()?;
        }
        Ok(())
    }

    /// `await flush(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    pub fn flush(&mut self, namespace: Option<&str>) -> DbResult<()> {
        self.ensure_open_backend(namespace)?.flush(namespace)
    }

    /// `serialize_data(data)` of the backend in use: gzip at `compression_level` with
    /// the time of the clock as `mtime`, if compression is on.
    ///
    /// # Errors
    ///
    /// The errors of `gzip.compress`.
    pub fn serialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        if self.compression() {
            let mtime = crate::backend::clock_seconds();
            return compression::gzip_compress(data, self.compression_level(), mtime);
        }
        Ok(data.to_vec())
    }

    /// `deserialize_data(data)` of the backend in use.
    ///
    /// # Errors
    ///
    /// The errors of `gzip.decompress` other than `BadGzipFile`.
    pub fn deserialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        self.db.get().deserialize_data(data)
    }

    /// `await get_backend_stats(namespace=...)`.
    ///
    /// # Errors
    ///
    /// As the backend raises them.
    pub fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        self.ensure_open_backend(namespace)?
            .get_backend_stats(namespace)
    }
}

impl Storage for Database {
    fn class_name(&self) -> String {
        "Database".to_owned()
    }

    fn is_open(&self) -> bool {
        Database::is_open(self)
    }

    fn compression(&self) -> bool {
        Database::compression(self)
    }

    fn storage_path(&self) -> String {
        self.storage_path_text()
    }

    fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        Database::open(self, namespace)
    }

    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()> {
        self.ensure_open_backend(namespace)?
            .set_metadata(metadata, namespace)
    }

    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        self.ensure_open_backend(namespace)?.get_metadata(namespace)
    }

    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        self.ensure_open_backend(namespace)?
            .save_records(records, namespace)
    }

    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64> {
        self.ensure_open_backend(namespace)?
            .delete_records(keys, namespace)
    }

    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.ensure_open_backend(namespace)?
            .iterate_records(start_key, end_key, namespace, reverse)
    }

    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        self.ensure_open_backend(namespace)?
            .count_records(start_key, end_key, namespace)
    }

    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange> {
        self.ensure_open_backend(namespace)?
            .get_key_range(namespace)
    }

    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        Database::get_backend_stats(self, namespace)
    }

    fn serialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        Database::serialize_data(self, data)
    }

    fn deserialize_data(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        Database::deserialize_data(self, data)
    }
}
