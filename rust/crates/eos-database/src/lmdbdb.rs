//! `LMDBDatabase` of `core/database.py`: an LMDB environment in the storage folder, a
//! named database per namespace, and the metadata under `DATABASE_METADATA_KEY` in the
//! database of its namespace.
//!
//! The main database also holds one record per named database (its name, and the
//! `MDB_db` of LMDB as value): the default namespace sees them, as in Python.
//!
//! The bounds are `bytes`, and in `_extend_boundaries` the sentinels `UNBOUND_START`
//! and `UNBOUND_END` (`str`). `cursor.set_range` of a sentinel raises `TypeError`;
//! `key >= sentinel` asks the sentinel (`bytes` does not compare with `str`). The
//! counts test the bounds for truth, so `b""` there is no bound.

use eos_core::pathlib::{self, Fs, PyPath};

use crate::backend::{
    BackendConfig, DATABASE_METADATA_KEY, DatabaseBackend, KeyBound, KeyRange, Stat, Stats,
    mkdir_parents,
};
use crate::error::{DbError, DbResult};
use crate::lmdb::{Cursor, Dbi, Environment};
use crate::timestamp::{Op, Timestamp};

/// `map_size` of `LMDBDatabase()`: 10 GiB.
pub const MAP_SIZE: usize = 10 * 1024 * 1024 * 1024;

/// `max_dbs` of `lmdb.open` in `open`.
pub const MAX_DBS: u32 = 128;

/// `MAIN_DBI` of LMDB: the handle of the main database (`db=None`).
const MAIN_DBI: Dbi = 1;

/// The text of `type(self.env)` when there is no environment, as most methods spell it.
const WRONG_TPE: &str = "LMDB Environment is of wrong tpe `<class 'NoneType'>`.";

/// The same text as `iterate_records` spells it.
const WRONG_TYPE: &str = "LMDB Environment is of wrong type `<class 'NoneType'>`.";

/// `LMDBDatabase`.
#[derive(Debug)]
pub struct LmdbDatabase {
    /// What the backend reads from the configuration.
    pub config: BackendConfig,
    /// `default_namespace`.
    pub default_namespace: Option<String>,
    /// `env`.
    env: Option<Environment>,
    /// `_is_open`.
    is_open: bool,
    /// `_dbis`: the handles of the namespaces opened so far.
    dbis: Vec<(Option<String>, Dbi)>,
    /// The file operations.
    fs: Fs,
}

/// The `TypeError` of `cursor.set_range` for a sentinel.
fn not_bytes() -> DbError {
    DbError::new(
        "TypeError",
        "a bytes-like object is required, not '_DatabaseTimestampUnbound'",
    )
}

/// `key >= bound`, as Python compares `bytes` with a bound.
fn key_ge(key: &[u8], bound: &KeyBound) -> DbResult<bool> {
    match bound {
        KeyBound::Key(other) => Ok(key >= other.as_slice()),
        KeyBound::Sentinel(sentinel) => Ok(Timestamp::bytes_op(key, Op::Ge, sentinel)?),
    }
}

/// `cursor.set_range(bound)`.
fn set_range(cursor: &mut Cursor<'_>, bound: &KeyBound) -> DbResult<bool> {
    match bound {
        KeyBound::Key(key) => cursor.set_range(key),
        KeyBound::Sentinel(_) => Err(not_bytes()),
    }
}

/// `bool(bound)`: an empty key is false, a sentinel (a non-empty `str`) true.
fn truthy(bound: Option<&KeyBound>) -> Option<&KeyBound> {
    bound.filter(|b| !matches!(b, KeyBound::Key(key) if key.is_empty()))
}

impl LmdbDatabase {
    /// `LMDBDatabase()`.
    // WAITING (eos-cache): `SingletonMixin` makes every `LMDBDatabase()` the same
    // object, and its `__init__` runs again on each call (dropping the environment
    // without closing it, so that the next `open` finds the files "already open in
    // this process"); the caller holds the one backend until then.
    pub fn new(config: BackendConfig) -> Self {
        Self {
            config,
            default_namespace: None,
            env: None,
            is_open: false,
            dbis: vec![(None, MAIN_DBI)],
            fs: Fs::new(""),
        }
    }

    /// `self.env` when it is an `lmdb.Environment`, else `error`.
    fn env(&self, error: impl FnOnce() -> DbError) -> DbResult<&Environment> {
        self.env.as_ref().ok_or_else(error)
    }

    /// `_ensure_dbi(namespace=...)`: the handle of the namespace, or of the default one,
    /// opened (and created) once.
    fn ensure_dbi(&mut self, namespace: Option<&str>) -> DbResult<Dbi> {
        let name = namespace
            .map(str::to_owned)
            .or_else(|| self.default_namespace.clone());
        if let Some((_, dbi)) = self.dbis.iter().find(|(n, _)| *n == name) {
            return Ok(*dbi);
        }
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = match &name {
            None => MAIN_DBI,
            Some(text) => env.open_db(text.as_bytes())?,
        };
        self.dbis.push((name, dbi));
        Ok(dbi)
    }

    /// `compact()`: a compacted copy of the environment replaces its files.
    ///
    /// # Errors
    ///
    /// `RuntimeError("Database not open")` without an environment; the errors of
    /// making the folder of the copy, of the copy, of replacing the files and of
    /// opening again. Errors of removing old copies and of closing are logged and
    /// ignored, as in Python.
    pub fn compact(&mut self) -> DbResult<()> {
        if self.env.is_none() {
            return Err(DbError::runtime("Database not open"));
        }
        let orig = self.storage_py_path();
        let parent = orig.parent();
        let named = |suffix: &[u8]| [orig.name(), suffix].concat();
        let backup = parent.join(named(b"_compact_tmp"));
        let final_backup = parent.join(named(b"_compact"));
        // One `try` for both, `except Exception: logger.exception(...)`.
        let _ = self
            .remove_if_exists(&backup)
            .and_then(|()| self.remove_if_exists(&final_backup));
        let result = self.compact_into(&orig, &backup, &final_backup);
        let _ = self
            .remove_if_exists(&backup)
            .and_then(|()| self.remove_if_exists(&final_backup));
        result
    }

    /// `if path.exists(): shutil.rmtree(path)`.
    fn remove_if_exists(&self, path: &PyPath) -> DbResult<()> {
        if self.fs.exists(path)? {
            rmtree(&self.fs, path)?;
        }
        Ok(())
    }

    /// The `try` body of `compact`.
    fn compact_into(
        &mut self,
        orig: &PyPath,
        backup: &PyPath,
        final_backup: &PyPath,
    ) -> DbResult<()> {
        mkdir_exclusive(&self.fs, backup)?;
        self.env(|| DbError::runtime("Database not open"))?
            .copy_compact(&backup.text())?;
        let _ = self.close();
        let replaced = (|| -> DbResult<()> {
            if self.fs.exists(orig)? {
                rmtree(&self.fs, orig)?;
            }
            shutil_move(&self.fs, backup, final_backup)?;
            shutil_move(&self.fs, final_backup, orig)
        })();
        if let Err(error) = replaced {
            if self.fs.exists(final_backup).unwrap_or(false)
                && !self.fs.exists(orig).unwrap_or(true)
            {
                let _ = shutil_move(&self.fs, final_backup, orig);
            }
            return Err(error);
        }
        self.open(None)
    }
}

/// `path.mkdir(parents=True, exist_ok=False)`.
fn mkdir_exclusive(fs: &Fs, path: &PyPath) -> DbResult<()> {
    match std::fs::create_dir(fs.os_path(path)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent();
            if parent == *path {
                return Err(pathlib::os_error(&error, path.as_bytes()).into());
            }
            mkdir_parents(fs, &parent)?;
            std::fs::create_dir(fs.os_path(path))
                .map_err(|e| pathlib::os_error(&e, path.as_bytes()).into())
        }
        Err(error) => Err(pathlib::os_error(&error, path.as_bytes()).into()),
    }
}

/// `shutil.rmtree(path)` without recursion: the files and links of each folder are
/// removed, then the folder. The first error is raised with the name it was for.
///
/// # Errors
///
/// `NotADirectoryError` for a path that is no folder (a link to one included); the
/// `OSError` of the first entry or folder that cannot be listed or removed.
pub fn rmtree(fs: &Fs, path: &PyPath) -> DbResult<()> {
    let meta = std::fs::symlink_metadata(fs.os_path(path))
        .map_err(|e| DbError::from(pathlib::os_error(&e, path.as_bytes())))?;
    if !meta.is_dir() {
        let error = std::io::Error::from_raw_os_error(20);
        return Err(pathlib::os_error(&error, path.as_bytes()).into());
    }
    // Folders to empty, and folders emptied (to remove), outermost first.
    let mut pending = vec![path.clone()];
    let mut emptied = Vec::new();
    while let Some(folder) = pending.pop() {
        let entries = fs
            .scandir(&folder)
            .map_err(|e| DbError::from(pathlib::os_error(&e, folder.as_bytes())))?;
        for (name, is_dir) in entries {
            let entry = folder.join(&name);
            if is_dir {
                pending.push(entry);
            } else {
                std::fs::remove_file(fs.os_path(&entry))
                    .map_err(|e| DbError::from(pathlib::os_error(&e, entry.as_bytes())))?;
            }
        }
        emptied.push(folder);
    }
    while let Some(folder) = emptied.pop() {
        std::fs::remove_dir(fs.os_path(&folder))
            .map_err(|e| DbError::from(pathlib::os_error(&e, folder.as_bytes())))?;
    }
    Ok(())
}

/// `shutil.move(src, dst)`: into `dst` when that is a folder, else to `dst`, by
/// `os.rename`. Where that fails, Python copies a folder with `copytree`, whose
/// `os.makedirs(dst)` raises `FileExistsError` for a target that is there (a file where
/// the folder goes); the port raises that too, and refuses the copy itself.
///
/// # Errors
///
/// `shutil.Error` when the target exists inside `dst`; `FileExistsError` of
/// `copytree`; a refusal where Python would copy.
pub fn shutil_move(fs: &Fs, src: &PyPath, dst: &PyPath) -> DbResult<()> {
    // `os.path.isdir` and `os.path.exists`, which take every error for "no".
    let is_dir = |path: &PyPath| std::fs::metadata(fs.os_path(path)).is_ok_and(|m| m.is_dir());
    let exists = |path: &PyPath| std::fs::metadata(fs.os_path(path)).is_ok();
    let target = if is_dir(dst) {
        let inside = dst.join(src.name());
        if exists(&inside) {
            return Err(DbError::new(
                "Error",
                format!("Destination path '{}' already exists", inside.text()),
            ));
        }
        inside
    } else {
        dst.clone()
    };
    let Err(error) = std::fs::rename(fs.os_path(src), fs.os_path(&target)) else {
        return Ok(());
    };
    let src_is_dir = std::fs::symlink_metadata(fs.os_path(src)).is_ok_and(|m| m.is_dir());
    if src_is_dir && exists(&target) {
        let exists_error = std::io::Error::from_raw_os_error(17);
        return Err(pathlib::os_error(&exists_error, target.as_bytes()).into());
    }
    Err(DbError::unsupported(format!(
        "shutil.move where os.rename fails ({error}): Python copies the files"
    )))
}

impl DatabaseBackend for LmdbDatabase {
    fn class_name(&self) -> &'static str {
        "LMDBDatabase"
    }

    fn provider_id(&self) -> &'static str {
        "LMDB"
    }

    fn backend_config(&self) -> &BackendConfig {
        &self.config
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        if self.is_open {
            if namespace.is_some() {
                self.ensure_dbi(namespace)?;
            }
            return Ok(());
        }
        let storage = self.storage_py_path();
        mkdir_parents(&self.fs, &storage)?;
        self.env = Some(Environment::open(&storage.text(), MAP_SIZE, MAX_DBS)?);
        self.is_open = true;
        self.default_namespace = namespace.map(str::to_owned);
        if namespace.is_some() {
            self.ensure_dbi(namespace)?;
        }
        Ok(())
    }

    fn close(&mut self) -> DbResult<()> {
        if let Some(env) = &self.env {
            env.sync()?;
        }
        self.env = None;
        self.is_open = false;
        self.dbis.clear();
        Ok(())
    }

    fn flush(&mut self, _namespace: Option<&str>) -> DbResult<()> {
        self.env(|| DbError::value(WRONG_TPE))?.sync()
    }

    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()> {
        self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let mut txn = env.begin(true)?;
        match metadata {
            None => {
                txn.delete(DATABASE_METADATA_KEY, dbi)?;
            }
            Some(data) => {
                txn.put(DATABASE_METADATA_KEY, data, dbi)?;
            }
        }
        txn.commit()
    }

    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let txn = env.begin(false)?;
        let mut cursor = txn.cursor(dbi)?;
        if !cursor.set_range(DATABASE_METADATA_KEY)? || cursor.key() != DATABASE_METADATA_KEY {
            return Ok(None);
        }
        if cursor.value().len() > crate::backend::MAX_RECORD_BYTES {
            return Err(DbError::value("Stored metadata exceeds the size limit"));
        }
        Ok(Some(cursor.value().to_vec()))
    }

    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let mut txn = env.begin(true)?;
        let mut saved = 0;
        for (key, value) in records {
            if txn.put(key, value, dbi)? {
                saved += 1;
            }
        }
        txn.commit()?;
        Ok(saved)
    }

    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64> {
        self.env(|| DbError::runtime("Database not open"))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime("Database not open"))?;
        let mut txn = env.begin(true)?;
        let mut deleted = 0;
        for key in keys {
            if txn.delete(key, dbi)? {
                deleted += 1;
            }
        }
        txn.commit()?;
        Ok(deleted)
    }

    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.read_records(start_key, end_key, namespace, reverse, None)
    }

    fn record_page(
        &mut self,
        start: Option<&KeyBound>,
        end: Option<&KeyBound>,
        namespace: &str,
        reverse: bool,
        limit: usize,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.read_records(start, end, Some(namespace), reverse, Some(limit))
    }

    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let txn = env.begin(false)?;
        let mut cursor = txn.cursor(dbi)?;
        let positioned = match truthy(start_key) {
            Some(start) => set_range(&mut cursor, start)?,
            None => cursor.first()?,
        };
        if !positioned {
            return Ok(0);
        }
        let mut count = 0;
        loop {
            let key = cursor.key();
            if let Some(end) = truthy(end_key)
                && key_ge(key, end)?
            {
                break;
            }
            if key != DATABASE_METADATA_KEY {
                count += 1;
            }
            if !cursor.next()? {
                break;
            }
        }
        Ok(count)
    }

    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange> {
        self.env(|| DbError::runtime(WRONG_TPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let txn = env.begin(false)?;
        let mut cursor = txn.cursor(dbi)?;
        if !cursor.first()? {
            return Ok((None, None));
        }
        if cursor.key() == DATABASE_METADATA_KEY && !cursor.next()? {
            return Ok((None, None));
        }
        let min_key = cursor.key().to_vec();
        if !cursor.last()? {
            return Ok((None, None));
        }
        if cursor.key() == DATABASE_METADATA_KEY && !cursor.prev()? {
            return Ok((None, None));
        }
        Ok((Some(min_key), Some(cursor.key().to_vec())))
    }

    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        if self.env.is_none() {
            return Ok(Vec::new());
        }
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TPE))?;
        let (stat, info) = {
            let txn = env.begin(false)?;
            (txn.stat(dbi)?, env.info()?)
        };
        // `namespace or self.default_namespace`.
        let shown = namespace
            .filter(|ns| !ns.is_empty())
            .map(str::to_owned)
            .or_else(|| self.default_namespace.clone());
        Ok(vec![
            ("backend".to_owned(), Stat::str("lmdb")),
            ("entries".to_owned(), Stat::Int(stat.entries)),
            ("page_size".to_owned(), Stat::Int(stat.psize)),
            ("depth".to_owned(), Stat::Int(stat.depth)),
            ("branch_pages".to_owned(), Stat::Int(stat.branch_pages)),
            ("leaf_pages".to_owned(), Stat::Int(stat.leaf_pages)),
            ("overflow_pages".to_owned(), Stat::Int(stat.overflow_pages)),
            ("map_size".to_owned(), Stat::Int(info.map_size)),
            ("last_pgno".to_owned(), Stat::Int(info.last_pgno)),
            ("last_txnid".to_owned(), Stat::Int(info.last_txnid)),
            ("namespace".to_owned(), shown.map_or(Stat::None, Stat::Str)),
        ])
    }
}

impl LmdbDatabase {
    fn read_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
        limit: Option<usize>,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        self.env(|| DbError::runtime(WRONG_TYPE))?;
        let dbi = self.ensure_dbi(namespace)?;
        let env = self.env(|| DbError::runtime(WRONG_TYPE))?;
        let txn = env.begin(false)?;
        let mut cursor = txn.cursor(dbi)?;
        let mut results = Vec::new();
        let mut positioned = if reverse {
            match end_key {
                Some(end) if set_range(&mut cursor, end)? => cursor.prev()?,
                _ => cursor.last()?,
            }
        } else {
            match start_key {
                Some(start) => set_range(&mut cursor, start)?,
                None => cursor.first()?,
            }
        };
        while positioned {
            let key = cursor.key();
            if !reverse
                && let Some(end) = end_key
                && key_ge(key, end)?
            {
                break;
            }
            if key != DATABASE_METADATA_KEY {
                if reverse
                    && let Some(start) = start_key
                    && !key_ge(key, start)?
                {
                    break;
                }
                let value = cursor.value();
                if limit.is_some() && value.len() > crate::backend::MAX_RECORD_BYTES {
                    return Err(DbError::value("Stored record exceeds the size limit"));
                }
                results.push((key.to_vec(), value.to_vec()));
                if Some(results.len()) == limit {
                    break;
                }
            }
            positioned = if reverse {
                cursor.prev()?
            } else {
                cursor.next()?
            };
        }
        Ok(results)
    }
}
