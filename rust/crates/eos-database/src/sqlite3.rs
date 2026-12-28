//! Python's `sqlite3` interface used by `core/database.py` and the adaptive PV store.
//! Statements share a bounded per-connection cache. Like `isolation_level=None`,
//! calls run in autocommit mode unless the caller explicitly starts a transaction.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::types::{ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Error, ErrorCode, OpenFlags, Row, TransactionBehavior, params_from_iter};

use crate::error::{DbError, DbResult};

/// A value of a column or a parameter.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    /// `None` (`NULL`).
    Null,
    /// `int` (`INTEGER`).
    Int(i64),
    /// `float` (`REAL`).
    Float(f64),
    /// `str` (`TEXT`).
    Text(String),
    /// `bytes` (`BLOB`).
    Blob(Vec<u8>),
}

/// A parameter of a statement.
#[derive(Debug, Clone, Copy)]
pub enum Param<'a> {
    /// A `str`, bound with `sqlite3_bind_text`.
    Text(&'a str),
    /// A `bytes`, bound with `sqlite3_bind_blob`.
    Blob(&'a [u8]),
}

impl ToSql for Param<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        match self {
            Self::Text(text) => text.to_sql(),
            Self::Blob(bytes) => bytes.to_sql(),
        }
    }
}

impl SqlValue {
    pub(crate) fn read(row: &Row<'_>, index: usize) -> DbResult<Self> {
        Ok(match row.get_ref(index)? {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(value) => Self::Int(value),
            ValueRef::Real(value) => Self::Float(value),
            ValueRef::Text(bytes) => Self::Text(
                std::str::from_utf8(bytes)
                    .map_err(|_| DbError::unsupported("a TEXT column of SQLite that is not UTF-8"))?
                    .to_owned(),
            ),
            ValueRef::Blob(bytes) => Self::Blob(bytes.to_vec()),
        })
    }
}

/// Map the primary result code as CPython does in `Modules/_sqlite/util.c`.
fn sqlite_error(code: ErrorCode, message: String) -> DbError {
    let class = match code {
        ErrorCode::InternalMalfunction | ErrorCode::NotFound => "InternalError",
        ErrorCode::OutOfMemory => return DbError::new("MemoryError", ""),
        ErrorCode::PermissionDenied
        | ErrorCode::OperationAborted
        | ErrorCode::DatabaseBusy
        | ErrorCode::DatabaseLocked
        | ErrorCode::ReadOnly
        | ErrorCode::OperationInterrupted
        | ErrorCode::SystemIoFailure
        | ErrorCode::DiskFull
        | ErrorCode::CannotOpen
        | ErrorCode::FileLockingProtocolFailed
        | ErrorCode::SchemaChanged
        | ErrorCode::Unknown => "OperationalError",
        ErrorCode::TooBig => "DataError",
        ErrorCode::ConstraintViolation | ErrorCode::TypeMismatch => "IntegrityError",
        ErrorCode::ApiMisuse | ErrorCode::ParameterOutOfRange => "InterfaceError",
        _ => "DatabaseError",
    };
    DbError::new(class, message)
}

impl From<Error> for DbError {
    fn from(error: Error) -> Self {
        match error {
            Error::SqliteFailure(code, msg) => {
                sqlite_error(code.code, msg.unwrap_or_else(|| code.to_string()))
            }
            Error::SqlInputError { error, msg, .. } => sqlite_error(error.code, msg),
            Error::MultipleStatement => Self::new(
                "ProgrammingError",
                "You can only execute one statement at a time.",
            ),
            Error::InvalidParameterCount(given, wanted) => Self::new(
                "ProgrammingError",
                format!(
                    "Incorrect number of bindings supplied. The current statement uses \
                     {wanted}, and there are {given} supplied."
                ),
            ),
            other => Self::new("DatabaseError", other.to_string()),
        }
    }
}

/// A connection: `sqlite3.Connection`.
#[derive(Debug)]
pub struct Connection {
    db: rusqlite::Connection,
}

impl Connection {
    /// Open a filename as raw Unix bytes, without interpreting it as a URI.
    ///
    /// # Errors
    ///
    /// `ValueError` on an embedded NUL or the exception from SQLite.
    pub fn connect(path: &[u8]) -> DbResult<Self> {
        if path.contains(&0) {
            return Err(DbError::value("embedded null byte"));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        Self::open(path, flags)
    }

    /// Open an existing file that only this process writes, and that it does not write now.
    /// A closed database is read without locks, so nothing is created beside it. After a
    /// crash its write-ahead log is read too, for which SQLite needs its shared memory file.
    ///
    /// # Errors
    ///
    /// `ValueError` on an embedded NUL or the exception from SQLite.
    pub fn connect_read_only(path: &[u8]) -> DbResult<Self> {
        if path.contains(&0) {
            return Err(DbError::value("embedded null byte"));
        }
        // An empty authority, so that no part of the path is taken for one.
        let mut uri = if path.starts_with(b"/") {
            b"file://".to_vec()
        } else {
            b"file:".to_vec()
        };
        for &byte in path {
            if byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte) {
                uri.push(byte);
            } else {
                uri.extend(format!("%{byte:02X}").bytes());
            }
        }
        let left = |suffix: &[u8]| {
            let log = [path, suffix].concat();
            std::fs::metadata(OsStr::from_bytes(&log)).is_ok_and(|log| log.len() > 0)
        };
        if !left(b"-wal") && !left(b"-journal") {
            uri.extend(b"?immutable=1");
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        Self::open(&uri, flags)
    }

    fn open(path: &[u8], flags: OpenFlags) -> DbResult<Self> {
        // rusqlite installs the same five-second busy timeout as sqlite3.connect.
        let db = rusqlite::Connection::open_with_flags(OsStr::from_bytes(path), flags).map_err(
            |error| {
                // rusqlite appends the filename to SQLite's message on open failure.
                if error.sqlite_error_code() == Some(ErrorCode::CannotOpen) {
                    DbError::new("OperationalError", "unable to open database file")
                } else {
                    error.into()
                }
            },
        )?;
        Ok(Self { db })
    }

    /// Configure an owned local database for durable, append-only commits.
    /// Keep SQLite's automatic checkpoints and five-second busy timeout.
    ///
    /// # Errors
    /// SQLite cannot apply FULL synchronization or read a durable mode.
    /// Keep a working rollback journal if another reader prevents a switch.
    pub fn enable_local_wal(&mut self) -> DbResult<()> {
        let mode = self
            .execute("PRAGMA journal_mode=WAL", &[])
            .or_else(|_| self.execute("PRAGMA journal_mode", &[]))?;
        if !matches!(mode.first().and_then(|row| row.first()), Some(SqlValue::Text(s))
            if matches!(s.as_str(), "wal" | "delete" | "truncate" | "persist"))
        {
            return Err(DbError::runtime("SQLite requires a durable journal"));
        }
        self.execute("PRAGMA synchronous=FULL", &[])?;
        if self.execute("PRAGMA synchronous", &[])? != [vec![SqlValue::Int(2)]] {
            return Err(DbError::runtime("SQLite FULL synchronization unavailable"));
        }
        Ok(())
    }

    fn prepare(&self, sql: &str) -> DbResult<rusqlite::CachedStatement<'_>> {
        if sql.contains('\0') {
            return Err(DbError::new(
                "ProgrammingError",
                "the query contains a null character",
            ));
        }
        if sql.len() > i32::MAX as usize {
            return Err(DbError::new("DataError", "query string is too large"));
        }
        self.db.prepare_cached(sql).map_err(|error| {
            // rusqlite prepares the tail too. If it is invalid (e.g. references
            // a table created by the first statement), Python still reports
            // multiple statements. Let SQLite parse the first statement alone.
            if sql.contains(';')
                && matches!(rusqlite::Batch::new(&self.db, sql).next(), Ok(Some(_)))
            {
                Error::MultipleStatement.into()
            } else {
                error.into()
            }
        })
    }

    /// Convert records as SQLite produces them, avoiding a temporary vector per row.
    pub(crate) fn query<T>(
        &self,
        sql: &str,
        params: &[Param<'_>],
        read: impl Fn(&Row<'_>) -> DbResult<T>,
    ) -> DbResult<Vec<T>> {
        let mut statement = self.prepare(sql)?;
        let mut rows = Self::bind(&mut statement, params)?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(read(row)?);
        }
        Ok(result)
    }

    fn bind<'stmt>(
        statement: &'stmt mut rusqlite::Statement<'_>,
        params: &[Param<'_>],
    ) -> DbResult<rusqlite::Rows<'stmt>> {
        let wanted = statement.parameter_count();
        if params.len() != wanted {
            return Err(Error::InvalidParameterCount(params.len(), wanted).into());
        }
        Ok(statement.query(params_from_iter(params))?)
    }

    /// `connection.execute(sql, params).fetchall()`.
    ///
    /// # Errors
    ///
    /// The exception of preparing, binding or stepping the statement.
    pub fn execute(&mut self, sql: &str, params: &[Param<'_>]) -> DbResult<Vec<Vec<SqlValue>>> {
        self.query(sql, params, |row| {
            (0..row.as_ref().column_count())
                .map(|column| SqlValue::read(row, column))
                .collect()
        })
    }

    /// `connection.executemany(sql, rows).rowcount`.
    ///
    /// # Errors
    ///
    /// The exception of preparing or of a step. Earlier rows stay applied.
    pub fn executemany(&mut self, sql: &str, rows: &[Vec<Param<'_>>]) -> DbResult<i64> {
        let mut statement = self.prepare(sql)?;
        let mut count = 0;
        for params in rows {
            let mut result = Self::bind(&mut statement, params)?;
            while let Some(row) = result.next()? {
                for index in 0..row.as_ref().column_count() {
                    SqlValue::read(row, index)?;
                }
            }
            count += self.db.changes() as i64;
        }
        Ok(count)
    }

    /// Write a record batch with one lock, one statement and no per-row allocation.
    pub(crate) fn write_batch<'a, const N: usize>(
        &mut self,
        sql: &str,
        rows: impl Iterator<Item = [Param<'a>; N]>,
    ) -> DbResult<i64> {
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut count = 0;
        {
            let mut statement = transaction.prepare_cached(sql)?;
            for params in rows {
                count += statement.execute(params_from_iter(params))? as i64;
            }
        }
        transaction.commit()?;
        Ok(count)
    }

    /// Whether a transaction is open.
    pub fn in_transaction(&self) -> bool {
        !self.db.is_autocommit()
    }

    /// Commit the current transaction, if any.
    ///
    /// # Errors
    ///
    /// The exception of `COMMIT`.
    pub fn commit(&mut self) -> DbResult<()> {
        if self.in_transaction() {
            self.prepare("COMMIT")?.execute([])?;
        }
        Ok(())
    }

    /// Roll back the current transaction, if any.
    ///
    /// # Errors
    ///
    /// The exception of `ROLLBACK`.
    pub fn rollback(&mut self) -> DbResult<()> {
        if self.in_transaction() {
            self.prepare("ROLLBACK")?.execute([])?;
        }
        Ok(())
    }

    /// `with connection: body` (`pysqlite_connection_exit_impl`): commit when the body
    /// succeeds, roll back when it raises. A failed commit is rolled back and raised; a
    /// failed rollback raises its own error in place of the one before (which Python
    /// keeps as `__context__`).
    ///
    /// # Errors
    ///
    /// The exception of the body, of the commit or of the rollback.
    pub fn transaction<T>(&mut self, body: impl FnOnce(&mut Self) -> DbResult<T>) -> DbResult<T> {
        match body(self) {
            Ok(value) => match self.commit() {
                Ok(()) => Ok(value),
                Err(error) => {
                    self.rollback()?;
                    Err(error)
                }
            },
            Err(error) => {
                self.rollback()?;
                Err(error)
            }
        }
    }
}

/// `sqlite3.sqlite_version`: the version of the SQLite library.
pub fn sqlite_version() -> String {
    rusqlite::version().to_owned()
}
