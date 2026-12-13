//! The parts of the Python package `lmdb` (py-lmdb 3.0.0, its C extension) that
//! `LMDBDatabase` uses, over LMDB 0.9.24 built from the sources `lmdb-rkv-sys` bundles.
//!
//! - [`Environment::open`] is `lmdb.open(path, map_size=..., max_dbs=..., writemap=True,
//!   map_async=True, metasync=False, sync=False, lock=True)`: `os.mkdir(path, 0o755)`
//!   unless it is there, the check that the files are not open in this process already,
//!   the data version of an existing file, `mdb_env_create`, 126 readers, the flags
//!   `MDB_NOTLS | MDB_NOMETASYNC | MDB_NOSYNC | MDB_MAPASYNC | MDB_WRITEMAP` and
//!   `mdb_env_open` with mode `0o644`.
//! - [`Txn`] and [`Cursor`] are `Transaction` and `Cursor`: `put` and `delete` report
//!   whether they changed something, `get` gives `None` for a missing key, a cursor
//!   positions with `first`, `last`, `next`, `prev` and `set_range` (an empty key is
//!   `first`) and keeps the key and value it stands on.
//! - An error is `lmdb.Error` or its subclass of the result code, with the text
//!   `"{what}: {mdb_strerror(rc)}"` and, for four codes, a hint (`_error` of the
//!   package).

#![allow(unsafe_code)]

use std::collections::HashSet;
use std::ffi::{CStr, CString, c_int, c_uint};
use std::os::unix::fs::MetadataExt;
use std::ptr;
use std::sync::Mutex;

use lmdb_sys as ffi;

use crate::error::{DbError, DbResult};

/// The class of `lmdb` for a result code (`_error_map` of the package), and the hint
/// it adds to the text.
fn error_class(code: c_int) -> (&'static str, Option<&'static str>) {
    match code {
        -30799 => ("KeyExistsError", None),
        -30798 => ("NotFoundError", None),
        -30797 => ("PageNotFoundError", None),
        -30796 => ("CorruptedError", None),
        -30795 => ("PanicError", None),
        -30794 => ("VersionMismatchError", None),
        -30793 => ("InvalidError", None),
        -30792 => (
            "MapFullError",
            Some("Please use a larger Environment(map_size=) parameter"),
        ),
        -30791 => (
            "DbsFullError",
            Some("Please use a larger Environment(max_dbs=) parameter"),
        ),
        -30790 => (
            "ReadersFullError",
            Some("Please use a larger Environment(max_readers=) parameter"),
        ),
        -30789 => ("TlsFullError", None),
        -30788 => (
            "TxnFullError",
            Some("Please do less work within your transaction"),
        ),
        -30787 => ("CursorFullError", None),
        -30786 => ("PageFullError", None),
        -30785 => ("MapResizedError", None),
        -30784 => ("IncompatibleError", None),
        -30783 => ("BadRslotError", None),
        -30782 => ("BadTxnError", None),
        -30781 => ("BadValsizeError", None),
        -30780 => ("BadDbiError", None),
        -30779 => ("ProblemError", None),
        -30778 => ("BadChecksumError", None),
        -30777 => ("CryptoFailError", None),
        -30776 => ("EnvEncryptionError", None),
        -30770 | 13 => ("ReadonlyError", None),
        22 => ("InvalidParameterError", None),
        11 => ("LockError", None),
        12 => ("MemoryError", None),
        28 => ("DiskError", None),
        _ => ("Error", None),
    }
}

/// `_error(what, rc)`: the exception of a failed call.
fn lmdb_error(what: &str, code: c_int) -> DbError {
    // SAFETY: `mdb_strerror` returns a static NUL-terminated text, or a text of
    // `strerror` for a system error code.
    let reason = unsafe {
        let text = ffi::mdb_strerror(code);
        if text.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(CStr::from_ptr(text).to_bytes()).into_owned()
        }
    };
    let (class_name, hint) = error_class(code);
    let mut message = format!("{what}: {reason}");
    if let Some(hint) = hint {
        message.push_str(&format!(" ({hint})"));
    }
    DbError::new(class_name, message)
}

/// `lmdb.version()`: the version of the LMDB library.
pub fn version() -> (i64, i64, i64) {
    let (mut major, mut minor, mut patch): (c_int, c_int, c_int) = (0, 0, 0);
    // SAFETY: the three pointers are valid for the call.
    unsafe { ffi::mdb_version(&raw mut major, &raw mut minor, &raw mut patch) };
    (major.into(), minor.into(), patch.into())
}

/// The identity of a file: `(st_dev, st_ino)` (`_envid._file_key`).
type FileKey = (u64, u64);

/// The files of the environments open in this process (`_open_env_keys`).
static OPEN_ENV_KEYS: Mutex<Vec<FileKey>> = Mutex::new(Vec::new());

/// `_envid.env_keys(path, subdir=True)`: the keys of `data.mdb` and `lock.mdb` that
/// exist.
fn env_keys(path: &str) -> Vec<FileKey> {
    ["data.mdb", "lock.mdb"]
        .iter()
        .filter_map(|name| std::fs::metadata(format!("{path}/{name}")).ok())
        .map(|meta| (meta.dev(), meta.ino()))
        .collect()
}

/// One open or close of an environment at a time in this process: the check that the
/// files are not open, `mdb_env_open` and the registration of the files are one step,
/// and so are `mdb_env_close` and forgetting the files. LMDB forbids opening one
/// environment twice in a process.
static LIFECYCLE: Mutex<()> = Mutex::new(());

fn lifecycle() -> std::sync::MutexGuard<'static, ()> {
    LIFECYCLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn open_keys() -> std::sync::MutexGuard<'static, Vec<FileKey>> {
    OPEN_ENV_KEYS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The magic of an LMDB meta page.
const MDB_MAGIC: u32 = 0xBEEF_C0DE;

/// `_sniff_data_version(path, subdir=True)`: the data version beside the magic in the
/// first 64 bytes of `data.mdb`, `0` for a missing or unknown file.
fn sniff_data_version(path: &str) -> u32 {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(format!("{path}/data.mdb")) else {
        return 0;
    };
    let mut head = Vec::new();
    if file.take(64).read_to_end(&mut head).is_err() {
        return 0;
    }
    let word = |offset: usize| -> u32 {
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&head[offset..offset + 4]);
        u32::from_ne_bytes(bytes)
    };
    let mut offset = 0;
    while offset + 8 <= head.len() {
        if word(offset) == MDB_MAGIC {
            return word(offset + 4);
        }
        offset += 4;
    }
    0
}

/// A handle of a named database (`_Database`); `None` names the main database.
pub type Dbi = c_uint;

/// `env.info()`: the fields `LMDBDatabase` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvInfo {
    /// `map_size`.
    pub map_size: i64,
    /// `last_pgno`.
    pub last_pgno: i64,
    /// `last_txnid`.
    pub last_txnid: i64,
}

/// `txn.stat(db)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbStat {
    /// `psize`.
    pub psize: i64,
    /// `depth`.
    pub depth: i64,
    /// `branch_pages`.
    pub branch_pages: i64,
    /// `leaf_pages`.
    pub leaf_pages: i64,
    /// `overflow_pages`.
    pub overflow_pages: i64,
    /// `entries`.
    pub entries: i64,
}

fn to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// An environment: `lmdb.Environment`.
#[derive(Debug)]
pub struct Environment {
    env: *mut ffi::MDB_env,
    keys: Vec<FileKey>,
    /// Whether the files are registered as open; an environment that failed to open
    /// is closed without the lifecycle lock, which its `open` holds.
    registered: bool,
}

impl Environment {
    /// `lmdb.open(path, ...)` with the settings of `LMDBDatabase.open`.
    ///
    /// # Errors
    ///
    /// The `OSError` of `os.mkdir`; `lmdb.Error` when the files are open in this
    /// process already; the `lmdb` error of `mdb_env_open`, with the path as `what`; a
    /// refusal for files of the data format of LMDB 1.0, which py-lmdb opens with its
    /// LMDB 1.0 engine.
    pub fn open(path: &str, map_size: usize, max_dbs: c_uint) -> DbResult<Self> {
        let _lifecycle = lifecycle();
        let mut folder = std::fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o755);
        if let Err(error) = folder.create(path)
            && error.raw_os_error() != Some(17)
        {
            return Err(eos_core::pathlib::os_error(&error, path.as_bytes()).into());
        }
        let before = env_keys(path);
        if before.iter().any(|key| open_keys().contains(key)) {
            return Err(DbError::new(
                "Error",
                format!(
                    "The environment {} is already open in this process.",
                    eos_core::pytext::repr(&eos_core::pytext::fsdecode(path.as_bytes()))
                ),
            ));
        }
        match sniff_data_version(path) {
            0 | 1 => {}
            other => {
                return Err(DbError::unsupported(format!(
                    "an LMDB file of data version {other} (py-lmdb opens it with LMDB 1.0)"
                )));
            }
        }
        let Ok(name) = CString::new(path) else {
            return Err(DbError::value("embedded null byte"));
        };
        let mut env: *mut ffi::MDB_env = ptr::null_mut();
        // SAFETY: `env` receives a new handle.
        let code = unsafe { ffi::mdb_env_create(&raw mut env) };
        if code != 0 {
            return Err(lmdb_error("mdb_env_create", code));
        }
        let environment = Self {
            env,
            keys: Vec::new(),
            registered: false,
        };
        // SAFETY: `env` is the new handle, not yet open; `name` is NUL-terminated.
        let code = unsafe {
            let mut code = ffi::mdb_env_set_mapsize(env, map_size);
            if code != 0 {
                return Err(lmdb_error("mdb_env_set_mapsize", code));
            }
            code = ffi::mdb_env_set_maxreaders(env, 126);
            if code != 0 {
                return Err(lmdb_error("mdb_env_set_maxreaders", code));
            }
            code = ffi::mdb_env_set_maxdbs(env, max_dbs);
            if code != 0 {
                return Err(lmdb_error("mdb_env_set_maxdbs", code));
            }
            let flags = ffi::MDB_NOTLS
                | ffi::MDB_NOMETASYNC
                | ffi::MDB_NOSYNC
                | ffi::MDB_MAPASYNC
                | ffi::MDB_WRITEMAP;
            ffi::mdb_env_open(env, name.as_ptr(), flags, 0o644)
        };
        if code != 0 {
            return Err(lmdb_error(path, code));
        }
        // `with self.begin(db=object()) as txn: _Database(name=None, ...)`: the main
        // database is opened as py-lmdb opens it, which gives LMDB its key compare
        // function.
        {
            let txn = environment.begin(false)?;
            let mut dbi: Dbi = 0;
            // SAFETY: the read transaction is live; a NULL name is the main database.
            let code = unsafe { ffi::mdb_dbi_open(txn.txn, ptr::null(), 0, &raw mut dbi) };
            if code != 0 {
                return Err(lmdb_error("mdb_dbi_open", code));
            }
            txn.commit()?;
        }
        let mut environment = environment;
        environment.keys = env_keys(path);
        open_keys().extend(environment.keys.iter().copied());
        environment.registered = true;
        Ok(environment)
    }

    /// `env.begin(write=...)`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_txn_begin`.
    pub fn begin(&self, write: bool) -> DbResult<Txn<'_>> {
        let mut txn: *mut ffi::MDB_txn = ptr::null_mut();
        let flags = if write { 0 } else { ffi::MDB_RDONLY };
        // SAFETY: the environment is open; `txn` receives the transaction.
        let code = unsafe { ffi::mdb_txn_begin(self.env, ptr::null_mut(), flags, &raw mut txn) };
        if code != 0 {
            return Err(lmdb_error("mdb_txn_begin", code));
        }
        Ok(Txn {
            txn,
            _env: self,
            open: true,
        })
    }

    /// `env.open_db(name, create=True)`: `mdb_dbi_open` in a write transaction of its
    /// own, committed.
    ///
    /// # Errors
    ///
    /// The `lmdb` errors of the transaction and of `mdb_dbi_open`.
    pub fn open_db(&self, name: &[u8]) -> DbResult<Dbi> {
        let Ok(text) = CString::new(name) else {
            return Err(DbError::new("TypeError", "embedded null byte"));
        };
        let txn = self.begin(true)?;
        let mut dbi: Dbi = 0;
        // SAFETY: the write transaction is live; `text` is NUL-terminated.
        let code =
            unsafe { ffi::mdb_dbi_open(txn.txn, text.as_ptr(), ffi::MDB_CREATE, &raw mut dbi) };
        if code != 0 {
            return Err(lmdb_error("mdb_dbi_open", code));
        }
        txn.commit()?;
        Ok(dbi)
    }

    /// `env.sync()` (`force=False`).
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_env_sync`.
    pub fn sync(&self) -> DbResult<()> {
        // SAFETY: the environment is open.
        let code = unsafe { ffi::mdb_env_sync(self.env, 0) };
        if code != 0 {
            return Err(lmdb_error("mdb_env_sync", code));
        }
        Ok(())
    }

    /// `env.info()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_env_info`.
    pub fn info(&self) -> DbResult<EnvInfo> {
        // SAFETY: the environment is open; `info` is a plain C struct the call fills.
        unsafe {
            let mut info: ffi::MDB_envinfo = std::mem::zeroed();
            let code = ffi::mdb_env_info(self.env, &raw mut info);
            if code != 0 {
                return Err(lmdb_error("mdb_env_info", code));
            }
            Ok(EnvInfo {
                map_size: to_i64(info.me_mapsize),
                last_pgno: to_i64(info.me_last_pgno),
                last_txnid: to_i64(info.me_last_txnid),
            })
        }
    }

    /// `env.copy(path, compact=True)`: `mdb_env_copy2` with `MDB_CP_COMPACT`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_env_copy2`.
    pub fn copy_compact(&self, path: &str) -> DbResult<()> {
        let Ok(name) = CString::new(path) else {
            return Err(DbError::value("embedded null byte"));
        };
        // SAFETY: the environment is open; `name` is NUL-terminated.
        let code = unsafe { ffi::mdb_env_copy2(self.env, name.as_ptr(), ffi::MDB_CP_COMPACT) };
        if code != 0 {
            return Err(lmdb_error("mdb_env_copy2", code));
        }
        Ok(())
    }
}

impl Drop for Environment {
    /// `env.close()`: `mdb_env_close`, and the files are no longer open.
    fn drop(&mut self) {
        let lifecycle = self.registered.then(lifecycle);
        // SAFETY: the handle is open and closed once; every transaction borrows the
        // environment, so none outlives it.
        unsafe { ffi::mdb_env_close(self.env) };
        if self.registered {
            let mine: HashSet<FileKey> = self.keys.iter().copied().collect();
            open_keys().retain(|key| !mine.contains(key));
        }
        drop(lifecycle);
    }
}

/// A transaction: `lmdb.Transaction`; dropped without `commit`, it aborts.
#[derive(Debug)]
pub struct Txn<'e> {
    txn: *mut ffi::MDB_txn,
    _env: &'e Environment,
    open: bool,
}

/// An `MDB_val` of a slice.
fn val(data: &[u8]) -> ffi::MDB_val {
    ffi::MDB_val {
        mv_size: data.len(),
        mv_data: data.as_ptr().cast_mut().cast(),
    }
}

/// The bytes an `MDB_val` of LMDB points to.
///
/// # Safety
///
/// The value comes from LMDB and its transaction is live.
unsafe fn bytes_of(value: &ffi::MDB_val) -> Vec<u8> {
    if value.mv_size == 0 || value.mv_data.is_null() {
        return Vec::new();
    }
    // SAFETY: as the caller guarantees.
    unsafe { std::slice::from_raw_parts(value.mv_data.cast::<u8>(), value.mv_size).to_vec() }
}

impl Txn<'_> {
    /// `txn.commit()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_txn_commit`.
    pub fn commit(mut self) -> DbResult<()> {
        self.open = false;
        // SAFETY: the transaction is live and ends here (also on failure).
        let code = unsafe { ffi::mdb_txn_commit(self.txn) };
        if code != 0 {
            return Err(lmdb_error("mdb_txn_commit", code));
        }
        Ok(())
    }

    /// `txn.put(key, value, db=dbi)`: `False` where the key exists and may not be
    /// overwritten (never with the flags of the database code).
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_put`.
    pub fn put(&mut self, key: &[u8], value: &[u8], dbi: Dbi) -> DbResult<bool> {
        let (mut k, mut v) = (val(key), val(value));
        // SAFETY: the write transaction is live; LMDB copies the bytes.
        let code = unsafe { ffi::mdb_put(self.txn, dbi, &raw mut k, &raw mut v, 0) };
        match code {
            0 => Ok(true),
            ffi::MDB_KEYEXIST => Ok(false),
            _ => Err(lmdb_error("mdb_put", code)),
        }
    }

    /// `txn.delete(key, db=dbi)`: `False` for a missing key.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_del`.
    pub fn delete(&mut self, key: &[u8], dbi: Dbi) -> DbResult<bool> {
        let mut k = val(key);
        // SAFETY: the write transaction is live.
        let code = unsafe { ffi::mdb_del(self.txn, dbi, &raw mut k, ptr::null_mut()) };
        match code {
            0 => Ok(true),
            ffi::MDB_NOTFOUND => Ok(false),
            _ => Err(lmdb_error("mdb_del", code)),
        }
    }

    /// `txn.get(key, db=dbi)`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_get`.
    pub fn get(&self, key: &[u8], dbi: Dbi) -> DbResult<Option<Vec<u8>>> {
        let mut k = val(key);
        let mut v = val(&[]);
        // SAFETY: the transaction is live; the value is copied before it ends.
        unsafe {
            match ffi::mdb_get(self.txn, dbi, &raw mut k, &raw mut v) {
                0 => Ok(Some(bytes_of(&v))),
                ffi::MDB_NOTFOUND => Ok(None),
                code => Err(lmdb_error("mdb_get", code)),
            }
        }
    }

    /// `txn.stat(db)`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_stat`.
    pub fn stat(&self, dbi: Dbi) -> DbResult<DbStat> {
        // SAFETY: the transaction is live; `stat` is a plain C struct the call fills.
        unsafe {
            let mut stat: ffi::MDB_stat = std::mem::zeroed();
            let code = ffi::mdb_stat(self.txn, dbi, &raw mut stat);
            if code != 0 {
                return Err(lmdb_error("mdb_stat", code));
            }
            Ok(DbStat {
                psize: stat.ms_psize.into(),
                depth: stat.ms_depth.into(),
                branch_pages: to_i64(stat.ms_branch_pages),
                leaf_pages: to_i64(stat.ms_leaf_pages),
                overflow_pages: to_i64(stat.ms_overflow_pages),
                entries: to_i64(stat.ms_entries),
            })
        }
    }

    /// `txn.cursor(db)`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_open`.
    pub fn cursor(&self, dbi: Dbi) -> DbResult<Cursor<'_>> {
        let mut cursor: *mut ffi::MDB_cursor = ptr::null_mut();
        // SAFETY: the transaction is live; `cursor` receives the cursor.
        let code = unsafe { ffi::mdb_cursor_open(self.txn, dbi, &raw mut cursor) };
        if code != 0 {
            return Err(lmdb_error("mdb_cursor_open", code));
        }
        Ok(Cursor {
            cursor,
            _txn: self,
            key: Vec::new(),
            value: Vec::new(),
        })
    }
}

impl Drop for Txn<'_> {
    fn drop(&mut self) {
        if self.open {
            // SAFETY: the transaction is live and ends here; its cursors borrow it and
            // are closed before.
            unsafe { ffi::mdb_txn_abort(self.txn) };
        }
    }
}

/// A cursor: `lmdb.Cursor`, with the key and value it stands on.
#[derive(Debug)]
pub struct Cursor<'t> {
    cursor: *mut ffi::MDB_cursor,
    _txn: &'t Txn<'t>,
    key: Vec<u8>,
    value: Vec<u8>,
}

impl Cursor<'_> {
    /// `_cursor_get(op)` and `_cursor_get_kv(op, key, b"")`: `False` past the ends
    /// (the cursor then stands on the empty key).
    fn get(&mut self, op: ffi::MDB_cursor_op, key: Option<&[u8]>) -> DbResult<bool> {
        let mut k = val(key.unwrap_or(&[]));
        let mut v = val(&[]);
        // SAFETY: the cursor and its transaction are live; key and value are copied
        // before the next call on the cursor.
        unsafe {
            let code = ffi::mdb_cursor_get(self.cursor, &raw mut k, &raw mut v, op);
            if code == 0 {
                self.key = bytes_of(&k);
                self.value = bytes_of(&v);
                return Ok(true);
            }
            self.key.clear();
            self.value.clear();
            if code == ffi::MDB_NOTFOUND {
                Ok(false)
            } else {
                Err(lmdb_error("mdb_cursor_get", code))
            }
        }
    }

    /// `cursor.first()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_get`.
    pub fn first(&mut self) -> DbResult<bool> {
        self.get(ffi::MDB_FIRST, None)
    }

    /// `cursor.last()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_get`.
    pub fn last(&mut self) -> DbResult<bool> {
        self.get(ffi::MDB_LAST, None)
    }

    /// `cursor.next()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_get`.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> DbResult<bool> {
        self.get(ffi::MDB_NEXT, None)
    }

    /// `cursor.prev()`.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_get`.
    pub fn prev(&mut self) -> DbResult<bool> {
        self.get(ffi::MDB_PREV, None)
    }

    /// `cursor.set_range(key)`: the first key `>= key`; `first()` for the empty key.
    ///
    /// # Errors
    ///
    /// The `lmdb` error of `mdb_cursor_get`.
    pub fn set_range(&mut self, key: &[u8]) -> DbResult<bool> {
        if key.is_empty() {
            return self.first();
        }
        self.get(ffi::MDB_SET_RANGE, Some(key))
    }

    /// `cursor.key()`.
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// `cursor.value()`.
    pub fn value(&self) -> &[u8] {
        &self.value
    }
}

impl Drop for Cursor<'_> {
    fn drop(&mut self) {
        // SAFETY: the cursor is open and closed once, before its transaction ends.
        unsafe { ffi::mdb_cursor_close(self.cursor) };
    }
}
