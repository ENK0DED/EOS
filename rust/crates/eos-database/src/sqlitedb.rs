//! `SQLiteDatabase` of `core/database.py`: one SQLite file `data.db` in the storage
//! folder, a `namespace` column for the namespaces, and the metadata in a table of its
//! own.
//!
//! The schema statements are the texts of the reference, character for character: SQLite
//! keeps the text of each `CREATE` statement in the file, so the bytes of the file
//! follow them.
//!
//! The mixin passes the sentinels `UNBOUND_START` and `UNBOUND_END` as bounds of
//! `iterate_records`. They are `str`, so Python's `sqlite3` binds them as text, and
//! SQLite orders every blob after every text: `key >= 'UNBOUND_START'` holds for every
//! key and `key < 'UNBOUND_END'` for none. The port binds them as text too.

use eos_core::pathlib::{Fs, PyPath};

use crate::backend::{
    BackendConfig, DATABASE_METADATA_KEY, DatabaseBackend, KeyBound, KeyRange, RecordPage, Stat,
    Stats, mkdir_parents,
};
use crate::error::{DbError, DbResult};
use crate::sqlite3::{Connection, Param, SqlValue};

/// The `CREATE TABLE` of `records` in `open`.
const CREATE_RECORDS: &str = "
            CREATE TABLE IF NOT EXISTS records (
                namespace TEXT NOT NULL DEFAULT '',
                key BLOB NOT NULL,
                value BLOB NOT NULL,
                PRIMARY KEY (namespace, key)
            )
            ";

/// The `CREATE INDEX` in `open`.
const CREATE_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_namespace_key ON records(namespace, key)";

/// The `CREATE TABLE` of `metadata` in `set_metadata` and `get_metadata`.
const CREATE_METADATA: &str = "
                CREATE TABLE IF NOT EXISTS metadata (
                    namespace TEXT PRIMARY KEY,
                    value BLOB
                )
            ";

/// The upsert of `set_metadata`.
const UPSERT_METADATA: &str = "
                    INSERT INTO metadata(namespace, value)
                    VALUES (?, ?)
                    ON CONFLICT(namespace) DO UPDATE SET value=excluded.value
                ";

/// The text of `type(self.conn)` when there is no connection.
const NO_CONNECTION: &str = "SQLite connection is of wrong tpe `<class 'NoneType'>`.";

/// `SQLiteDatabase`.
#[derive(Debug)]
pub struct SqliteDatabase {
    /// What the backend reads from the configuration; `open` reads it again.
    pub config: BackendConfig,
    /// `default_namespace`.
    pub default_namespace: Option<String>,
    /// `db_file`: set by `__init__` and again by every `open`.
    db_file: PyPath,
    /// `conn`. A failed `open` can leave a connection without `is_open`, as in Python.
    conn: Option<Connection>,
    /// `_is_open`.
    is_open: bool,
    local_wal: bool,
    /// The file operations (`Path.mkdir`).
    fs: Fs,
}

impl SqliteDatabase {
    /// `SQLiteDatabase()`.
    // WAITING (eos-cache): `SingletonMixin` makes every `SQLiteDatabase()` the same
    // object, and its `__init__` runs again on each call (dropping the connection
    // without closing it); the caller holds the one backend until then.
    pub fn new(config: BackendConfig) -> Self {
        let mut backend = Self {
            config,
            default_namespace: None,
            db_file: PyPath::new(""),
            conn: None,
            is_open: false,
            local_wal: false,
            fs: Fs::new(""),
        };
        backend.db_file = backend.storage_py_path().join("data.db");
        backend
    }

    /// `db_file`.
    pub fn db_file(&self) -> &PyPath {
        &self.db_file
    }

    /// `_ns(namespace)`: the namespace, else the default one, else `""`.
    fn ns(&self, namespace: Option<&str>) -> String {
        namespace
            .or(self.default_namespace.as_deref())
            .unwrap_or("")
            .to_owned()
    }

    /// `self.conn` when it is a `sqlite3.Connection`, else `error`.
    fn connection(&mut self, error: impl FnOnce() -> DbError) -> DbResult<&mut Connection> {
        self.conn.as_mut().ok_or_else(error)
    }

    /// The `WHERE` clauses and parameters of `iterate_records` and `count_records`.
    fn bounds<'a>(
        ns: &'a str,
        start_key: Option<&'a KeyBound>,
        end_key: Option<&'a KeyBound>,
    ) -> (String, Vec<Param<'a>>) {
        // With STAT4, plain parameters on indexed comparisons trigger a reprepare
        // on every rebind. Unary + on the parameter preserves its storage class
        // (including text sentinels), while the bare column stays indexable.
        let mut clauses = vec!["namespace = +?", "key != +?"];
        let mut params = vec![Param::Text(ns), Param::Blob(DATABASE_METADATA_KEY)];
        if let Some(start) = start_key {
            clauses.push("key >= +?");
            params.push(bound_param(start));
        }
        if let Some(end) = end_key {
            clauses.push("key < +?");
            params.push(bound_param(end));
        }
        (clauses.join(" AND "), params)
    }
}

/// The parameter of a bound: bytes as a blob, a sentinel as its text.
fn bound_param(bound: &KeyBound) -> Param<'_> {
    match bound {
        KeyBound::Key(key) => Param::Blob(key),
        KeyBound::Sentinel(sentinel) => Param::Text(sentinel.text()),
    }
}

/// A column the reference reads as `bytes`.
fn blob(value: SqlValue) -> DbResult<Vec<u8>> {
    match value {
        SqlValue::Blob(bytes) => Ok(bytes),
        other => Err(DbError::unsupported(format!(
            "an SQLite key or value that is not a blob: {other:?}"
        ))),
    }
}

/// Read the record straight into its final key/value pair.
fn record(row: &rusqlite::Row<'_>) -> DbResult<(Vec<u8>, Vec<u8>)> {
    Ok((
        blob(SqlValue::read(row, 0)?)?,
        blob(SqlValue::read(row, 1)?)?,
    ))
}

/// A column the reference reads as `bytes` or `None`.
fn opt_blob(value: SqlValue) -> DbResult<Option<Vec<u8>>> {
    match value {
        SqlValue::Null => Ok(None),
        other => blob(other).map(Some),
    }
}

/// A column the reference reads as `int`.
fn int(value: &SqlValue) -> DbResult<i64> {
    match value {
        SqlValue::Int(number) => Ok(*number),
        other => Err(DbError::unsupported(format!(
            "an SQLite count that is not an integer: {other:?}"
        ))),
    }
}

/// The first row of a result (`fetchone()`); every statement here returns one.
fn first_row(rows: Vec<Vec<SqlValue>>) -> DbResult<Vec<SqlValue>> {
    rows.into_iter()
        .next()
        .ok_or_else(|| DbError::unsupported("an SQLite aggregate without a row"))
}

/// The column `index` of a row.
fn column(row: &mut [SqlValue], index: usize) -> SqlValue {
    row.get_mut(index).map_or(SqlValue::Null, |value| {
        std::mem::replace(value, SqlValue::Null)
    })
}

impl DatabaseBackend for SqliteDatabase {
    fn class_name(&self) -> &'static str {
        "SQLiteDatabase"
    }

    fn provider_id(&self) -> &'static str {
        "SQLite"
    }

    fn backend_config(&self) -> &BackendConfig {
        &self.config
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn open(&mut self, namespace: Option<&str>) -> DbResult<()> {
        if self.is_open {
            return Ok(());
        }
        let storage = self.storage_py_path();
        self.db_file = storage.join("data.db");
        mkdir_parents(&self.fs, &storage)?;
        self.conn = Some(Connection::connect(self.db_file.as_bytes())?);
        let conn = self.connection(|| DbError::runtime(NO_CONNECTION))?;
        conn.execute(CREATE_RECORDS, &[])?;
        conn.execute(CREATE_INDEX, &[])?;
        if self.local_wal {
            self.enable_local_wal()?;
        }
        self.is_open = true;
        self.default_namespace = namespace.map(str::to_owned);
        Ok(())
    }

    fn close(&mut self) -> DbResult<()> {
        if self.conn.take().is_some() {
            self.is_open = false;
        }
        Ok(())
    }

    fn flush(&mut self, _namespace: Option<&str>) -> DbResult<()> {
        self.connection(|| DbError::runtime(NO_CONNECTION))?
            .commit()
    }

    fn set_metadata(&mut self, metadata: Option<&[u8]>, namespace: Option<&str>) -> DbResult<()> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime("Database not open"))?;
        conn.transaction(|conn| {
            conn.execute(CREATE_METADATA, &[])?;
            match metadata {
                None => conn.execute(
                    "DELETE FROM metadata WHERE namespace=+?",
                    &[Param::Text(&ns)],
                )?,
                Some(data) => {
                    conn.execute(UPSERT_METADATA, &[Param::Text(&ns), Param::Blob(data)])?
                }
            };
            Ok(())
        })
    }

    fn get_metadata(&mut self, namespace: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime("Database not open"))?;
        let rows = conn.transaction(|conn| {
            conn.execute(CREATE_METADATA, &[])?;
            conn.execute(
                &format!(
                    "SELECT CASE WHEN value IS NULL OR (typeof(value) = 'blob' AND length(value) <= {})
                     THEN value ELSE -1 END FROM metadata WHERE namespace=+?",
                    crate::backend::MAX_RECORD_BYTES
                ),
                &[Param::Text(&ns)],
            )
        })?;
        match rows.into_iter().next() {
            Some(mut row) => opt_blob(column(&mut row, 0)),
            None => Ok(None),
        }
    }

    fn save_records(
        &mut self,
        records: &[(Vec<u8>, Vec<u8>)],
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime("Database not open"))?;
        if records.is_empty() {
            return Ok(0);
        }
        let rows = records
            .iter()
            .map(|(key, value)| [Param::Text(&ns), Param::Blob(key), Param::Blob(value)]);
        conn.write_batch(
            "INSERT OR REPLACE INTO records (namespace, key, value) VALUES (?, ?, ?)",
            rows,
        )?;
        Ok(i64::try_from(records.len()).unwrap_or(i64::MAX))
    }

    fn delete_records(&mut self, keys: &[Vec<u8>], namespace: Option<&str>) -> DbResult<i64> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime("Database not open"))?;
        if keys.is_empty() {
            return Ok(0);
        }
        let rows = keys.iter().map(|key| [Param::Text(&ns), Param::Blob(key)]);
        conn.write_batch(
            "DELETE FROM records WHERE namespace = +? AND key = +?",
            rows,
        )
    }

    fn iterate_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
        reverse: bool,
    ) -> DbResult<Vec<(Vec<u8>, Vec<u8>)>> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime(NO_CONNECTION))?;
        let order = if reverse { "DESC" } else { "ASC" };
        let (where_sql, params) = Self::bounds(&ns, start_key, end_key);
        let sql = format!("SELECT key, value FROM records WHERE {where_sql} ORDER BY key {order}");
        conn.query(&sql, &params, record)
    }

    fn record_page(
        &mut self,
        start: Option<&KeyBound>,
        end: Option<&KeyBound>,
        namespace: &str,
        reverse: bool,
        limit: usize,
    ) -> DbResult<RecordPage> {
        let conn = self.connection(|| DbError::runtime(NO_CONNECTION))?;
        let (where_sql, params) = Self::bounds(namespace, start, end);
        let order = if reverse { "DESC" } else { "ASC" };
        // SQLite can inspect blob lengths without reading the whole blob. Reject
        // oversized columns before the driver copies them into the result.
        let max = crate::backend::MAX_RECORD_BYTES;
        let sql = format!(
            "SELECT CASE WHEN typeof(key) = 'blob' AND length(key) <= 16 THEN key END,
                    CASE WHEN typeof(value) = 'blob' AND length(value) <= {max} THEN value END
             FROM records WHERE {where_sql} ORDER BY key {order} LIMIT {limit}"
        );
        conn.query(&sql, &params, |row| {
            Ok((
                blob(SqlValue::read(row, 0)?)?,
                opt_blob(SqlValue::read(row, 1)?)?,
            ))
        })
    }

    fn count_records(
        &mut self,
        start_key: Option<&KeyBound>,
        end_key: Option<&KeyBound>,
        namespace: Option<&str>,
    ) -> DbResult<i64> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::runtime(NO_CONNECTION))?;
        let (where_sql, params) = Self::bounds(&ns, start_key, end_key);
        let sql = format!("SELECT COUNT(*) FROM records WHERE {where_sql}");
        int(&first_row(conn.execute(&sql, &params)?)?[0])
    }

    fn get_key_range(&mut self, namespace: Option<&str>) -> DbResult<KeyRange> {
        let ns = self.ns(namespace);
        let conn = self.connection(|| DbError::value(NO_CONNECTION))?;
        let mut row = first_row(conn.execute(
            "SELECT MIN(key), MAX(key) FROM records WHERE namespace = +? and key != +?",
            &[Param::Text(&ns), Param::Blob(DATABASE_METADATA_KEY)],
        )?)?;
        Ok((
            opt_blob(column(&mut row, 0))?,
            opt_blob(column(&mut row, 1))?,
        ))
    }

    fn get_backend_stats(&mut self, namespace: Option<&str>) -> DbResult<Stats> {
        let ns = self.ns(namespace);
        let file_path = self.db_file.text();
        let Some(conn) = self.conn.as_mut() else {
            return Ok(Vec::new());
        };
        let pages = first_row(conn.execute(
            "SELECT page_count, page_size FROM pragma_page_count(), pragma_page_size()",
            &[],
        )?)?;
        let page_count = int(&pages[0])?;
        let page_size = int(&pages[1])?;
        let namespace_count = int(&first_row(conn.execute(
            "SELECT COUNT(*) FROM records WHERE namespace = +?",
            &[Param::Text(&ns)],
        )?)?[0])?;
        // Python's int does not overflow; SQLite's page count and size keep the
        // product far below i64::MAX (at most 0xfffffffe pages of 65536 bytes).
        let database_size = page_count.saturating_mul(page_size);
        Ok(vec![
            ("backend".to_owned(), Stat::str("sqlite")),
            ("page_count".to_owned(), Stat::Int(page_count)),
            ("page_size".to_owned(), Stat::Int(page_size)),
            ("database_size".to_owned(), Stat::Int(database_size)),
            ("file_path".to_owned(), Stat::Str(file_path)),
            ("namespace".to_owned(), Stat::Str(ns)),
            ("namespace_count".to_owned(), Stat::Int(namespace_count)),
        ])
    }
}

impl SqliteDatabase {
    /// Return time-series keys in either direction without reading their values.
    ///
    /// # Errors
    /// The backend is closed, SQLite fails, or a key is malformed.
    pub fn timestamp_page(
        &mut self,
        start: Option<&KeyBound>,
        end: Option<&KeyBound>,
        namespace: &str,
        reverse: bool,
        limit: usize,
    ) -> DbResult<Vec<Vec<u8>>> {
        let conn = self.connection(|| DbError::runtime(NO_CONNECTION))?;
        let (where_sql, params) = Self::bounds(namespace, start, end);
        let order = if reverse { "DESC" } else { "ASC" };
        let sql = format!(
            "SELECT CASE WHEN typeof(key) = 'blob' AND length(key) = 16 THEN key END
             FROM records WHERE {where_sql} ORDER BY key {order} LIMIT {limit}"
        );
        conn.query(&sql, &params, |row| blob(SqlValue::read(row, 0)?))
    }

    /// Use durable WAL commits for the installation's local record store.
    ///
    /// # Errors
    /// The backend is closed or the journal mode cannot be set.
    pub fn enable_local_wal(&mut self) -> DbResult<()> {
        self.connection(|| DbError::runtime(NO_CONNECTION))?
            .enable_local_wal()?;
        self.local_wal = true;
        Ok(())
    }

    /// `vacuum()`.
    ///
    /// # Errors
    ///
    /// `RuntimeError("Database not open")` without a connection; the exception of
    /// `VACUUM`.
    pub fn vacuum(&mut self) -> DbResult<()> {
        let conn = self.connection(|| DbError::runtime("Database not open"))?;
        conn.execute("VACUUM", &[])?;
        Ok(())
    }
}
