//! The parts of Python's `sqlite3` module (CPython 3.13, `Modules/_sqlite`) that
//! `SQLiteDatabase` uses, over the SQLite library that `libsqlite3-sys` builds from its
//! bundled sources.
//!
//! - [`Connection::connect`] is `sqlite3.connect(path, isolation_level=None)`:
//!   `sqlite3_open_v2` with `SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE` and a busy
//!   timeout of 5000 ms (`timeout=5.0`). With `isolation_level=None` the module never
//!   begins a transaction itself.
//! - [`Connection::execute`] and [`Connection::executemany`] prepare with
//!   `sqlite3_prepare_v2`, bind `str` as text and `bytes` as a blob (`SQLITE_TRANSIENT`),
//!   and step to the end. Rows come as [`SqlValue`]s, as `_pysqlite_fetch_one_row`
//!   converts the column types.
//! - [`Connection::commit`] and [`Connection::rollback`] run `COMMIT` and `ROLLBACK`
//!   only inside a transaction (`sqlite3_get_autocommit`), as the module does in its
//!   legacy transaction control.
//! - An error is the exception `_pysqlite_seterror` raises: the class of the primary
//!   result code (`get_exception_class` of `util.c`) with `sqlite3_errmsg` as text.
//!
//! The module caches prepared statements; this port finalizes each one when its
//! rows are read. The difference is not visible: the module resets a statement once its
//! last row is fetched, and the database code always reads to the end.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_int};
use std::ptr;

use libsqlite3_sys as ffi;

use crate::error::{DbError, DbResult};

unsafe extern "C" {
    /// `sqlite3_close_v2`, which the module calls and the bindings of the crate leave
    /// out; the library it builds has it.
    fn sqlite3_close_v2(db: *mut ffi::sqlite3) -> c_int;
}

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

/// `get_exception_class` of `Modules/_sqlite/util.c`: the class of a primary result
/// code. `None` for `SQLITE_OK`, where the module raises nothing.
fn exception_class(code: c_int) -> Option<&'static str> {
    Some(match code {
        ffi::SQLITE_OK => return None,
        ffi::SQLITE_INTERNAL | ffi::SQLITE_NOTFOUND => "InternalError",
        ffi::SQLITE_NOMEM => "MemoryError",
        ffi::SQLITE_ERROR
        | ffi::SQLITE_PERM
        | ffi::SQLITE_ABORT
        | ffi::SQLITE_BUSY
        | ffi::SQLITE_LOCKED
        | ffi::SQLITE_READONLY
        | ffi::SQLITE_INTERRUPT
        | ffi::SQLITE_IOERR
        | ffi::SQLITE_FULL
        | ffi::SQLITE_CANTOPEN
        | ffi::SQLITE_PROTOCOL
        | ffi::SQLITE_EMPTY
        | ffi::SQLITE_SCHEMA => "OperationalError",
        ffi::SQLITE_TOOBIG => "DataError",
        ffi::SQLITE_CONSTRAINT | ffi::SQLITE_MISMATCH => "IntegrityError",
        ffi::SQLITE_MISUSE | ffi::SQLITE_RANGE => "InterfaceError",
        // SQLITE_CORRUPT and every other code.
        _ => "DatabaseError",
    })
}

/// `_pysqlite_seterror(db)`: the exception of the last error of a connection.
fn last_error(db: *mut ffi::sqlite3) -> DbError {
    // SAFETY: `db` is a handle `sqlite3_open_v2` gave (also after a failed open), not
    // yet closed; `sqlite3_errmsg` returns a NUL-terminated UTF-8 text the handle owns,
    // copied before the next call on it.
    let (code, message) = unsafe {
        let code = ffi::sqlite3_errcode(db);
        let text = ffi::sqlite3_errmsg(db);
        let message = if text.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(CStr::from_ptr(text).to_bytes()).into_owned()
        };
        (code, message)
    };
    match exception_class(code) {
        // `PyErr_NoMemory()`: a `MemoryError` without text.
        Some("MemoryError") => DbError::new("MemoryError", ""),
        Some(class_name) => DbError::new(class_name, message),
        // The module returns NULL without an exception: CPython's `SystemError`, whose
        // text names the method and its address.
        None => DbError::unsupported("an SQLite error with result code SQLITE_OK"),
    }
}

/// A connection: `sqlite3.Connection`.
#[derive(Debug)]
pub struct Connection {
    db: *mut ffi::sqlite3,
}

impl Connection {
    /// `sqlite3.connect(path, isolation_level=None, check_same_thread=False)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a path with a NUL byte (`PyUnicode_FSConverter`); the exception
    /// of `sqlite3_open_v2`, such as `OperationalError("unable to open database file")`.
    pub fn connect(path: &[u8]) -> DbResult<Self> {
        let Ok(name) = CString::new(path) else {
            return Err(DbError::value("embedded null byte"));
        };
        let mut db: *mut ffi::sqlite3 = ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; `db` receives a handle
        // (or NULL when SQLite cannot allocate one).
        let code = unsafe {
            ffi::sqlite3_open_v2(
                name.as_ptr(),
                &raw mut db,
                ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE,
                ptr::null(),
            )
        };
        if code == ffi::SQLITE_OK {
            // SAFETY: `db` is the open handle.
            unsafe { ffi::sqlite3_busy_timeout(db, 5000) };
            return Ok(Self { db });
        }
        if db.is_null() {
            return Err(DbError::new("MemoryError", ""));
        }
        let error = last_error(db);
        // SAFETY: the handle of the failed open is closed once, as the module does.
        unsafe { sqlite3_close_v2(db) };
        Err(error)
    }

    /// `connection.execute(sql, params).fetchall()`.
    ///
    /// # Errors
    ///
    /// The exception of preparing or of a step.
    pub fn execute(&mut self, sql: &str, params: &[Param<'_>]) -> DbResult<Vec<Vec<SqlValue>>> {
        let statement = Statement::prepare(self.db, sql)?;
        statement.bind(params)?;
        let rows = statement.rows();
        drop(statement);
        rows
    }

    /// `connection.executemany(sql, rows).rowcount`: the sum of `sqlite3_changes` of the
    /// steps.
    ///
    /// # Errors
    ///
    /// The exception of preparing or of a step; the rows before it stay applied.
    pub fn executemany(&mut self, sql: &str, rows: &[Vec<Param<'_>>]) -> DbResult<i64> {
        let statement = Statement::prepare(self.db, sql)?;
        let mut count = 0;
        for params in rows {
            statement.reset();
            statement.bind(params)?;
            statement.rows()?;
            // SAFETY: the connection is open.
            count += i64::from(unsafe { ffi::sqlite3_changes(self.db) });
        }
        Ok(count)
    }

    /// `not sqlite3_get_autocommit(db)`: a transaction is open.
    pub fn in_transaction(&self) -> bool {
        // SAFETY: the connection is open.
        unsafe { ffi::sqlite3_get_autocommit(self.db) == 0 }
    }

    /// Runs `COMMIT` or `ROLLBACK` as `pysqlite_connection_commit_impl` does: prepare,
    /// step, and the error of `sqlite3_finalize`.
    fn end_transaction(&mut self, sql: &CStr) -> DbResult<()> {
        if !self.in_transaction() {
            return Ok(());
        }
        let mut statement: *mut ffi::sqlite3_stmt = ptr::null_mut();
        // SAFETY: the connection is open and `sql` is NUL-terminated; the statement is
        // finalized once.
        let code = unsafe {
            let mut code = ffi::sqlite3_prepare_v2(
                self.db,
                sql.as_ptr(),
                -1,
                &raw mut statement,
                ptr::null_mut(),
            );
            if code == ffi::SQLITE_OK {
                ffi::sqlite3_step(statement);
                code = ffi::sqlite3_finalize(statement);
            }
            code
        };
        if code == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(last_error(self.db))
        }
    }

    /// `connection.commit()`.
    ///
    /// # Errors
    ///
    /// The exception of `COMMIT`.
    pub fn commit(&mut self) -> DbResult<()> {
        self.end_transaction(c"COMMIT")
    }

    /// `connection.rollback()`.
    ///
    /// # Errors
    ///
    /// The exception of `ROLLBACK`.
    pub fn rollback(&mut self) -> DbResult<()> {
        self.end_transaction(c"ROLLBACK")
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

impl Drop for Connection {
    /// `connection.close()`: `sqlite3_close_v2`, which the module asserts succeeds.
    fn drop(&mut self) {
        // SAFETY: the handle is open, every statement of this port is finalized, and it
        // is closed once.
        unsafe { sqlite3_close_v2(self.db) };
    }
}

/// Whether `sql` holds only whitespace and comments (`lstrip_sql` of `sqlite3`).
fn only_comments(mut sql: &[u8]) -> bool {
    loop {
        match sql {
            [] => return true,
            [b' ' | b'\t' | b'\n' | b'\r' | b'\x0c', rest @ ..] => sql = rest,
            [b'-', b'-', rest @ ..] => {
                let end = rest
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(rest.len(), |i| i + 1);
                sql = rest.get(end..).unwrap_or_default();
            }
            [b'/', b'*', rest @ ..] => {
                let Some(end) = rest.windows(2).position(|pair| pair == b"*/") else {
                    return true;
                };
                sql = rest.get(end + 2..).unwrap_or_default();
            }
            _ => return false,
        }
    }
}

/// A prepared statement, finalized when dropped.
struct Statement {
    db: *mut ffi::sqlite3,
    statement: *mut ffi::sqlite3_stmt,
}

impl Statement {
    /// `sqlite3_prepare_v2` of one statement, refused as `sqlite3` refuses them: SQL
    /// with a NUL character, and SQL with more than one statement (anything but
    /// whitespace and comments after the first).
    fn prepare(db: *mut ffi::sqlite3, sql: &str) -> DbResult<Self> {
        if sql.contains('\0') {
            return Err(DbError::new(
                "ProgrammingError",
                "the query contains a null character",
            ));
        }
        let Ok(length) = c_int::try_from(sql.len()) else {
            return Err(DbError::new("DataError", "query string is too large"));
        };
        let mut statement: *mut ffi::sqlite3_stmt = ptr::null_mut();
        let mut tail: *const std::ffi::c_char = ptr::null();
        // SAFETY: `sql` is valid for `length` bytes; `statement` receives the statement
        // or NULL and `tail` a pointer into `sql` after the first statement.
        let code = unsafe {
            ffi::sqlite3_prepare_v2(
                db,
                sql.as_ptr().cast(),
                length,
                &raw mut statement,
                &raw mut tail,
            )
        };
        if code != ffi::SQLITE_OK {
            return Err(last_error(db));
        }
        let prepared = Self { db, statement };
        let consumed = if tail.is_null() {
            sql.len()
        } else {
            (tail as usize).saturating_sub(sql.as_ptr() as usize)
        };
        if !only_comments(sql.as_bytes().get(consumed..).unwrap_or_default()) {
            return Err(DbError::new(
                "ProgrammingError",
                "You can only execute one statement at a time.",
            ));
        }
        Ok(prepared)
    }

    /// `sqlite3_reset`, whose result the module ignores before binding.
    fn reset(&self) {
        // SAFETY: the statement is prepared and not finalized.
        unsafe { ffi::sqlite3_reset(self.statement) };
    }

    /// Binds the parameters `1..=n` as `bind_param` of `cursor.c` binds `str` and
    /// `bytes`.
    fn bind(&self, params: &[Param<'_>]) -> DbResult<()> {
        // SAFETY: the statement is prepared and not finalized.
        let wanted = unsafe { ffi::sqlite3_bind_parameter_count(self.statement) };
        if usize::try_from(wanted).ok() != Some(params.len()) {
            return Err(DbError::new(
                "ProgrammingError",
                format!(
                    "Incorrect number of bindings supplied. The current statement uses \
                     {wanted}, and there are {} supplied.",
                    params.len()
                ),
            ));
        }
        for (index, param) in params.iter().enumerate() {
            let position = c_int::try_from(index + 1).unwrap_or(c_int::MAX);
            let code = match param {
                Param::Text(text) => {
                    let Ok(length) = c_int::try_from(text.len()) else {
                        return Err(DbError::new(
                            "OverflowError",
                            "string longer than INT_MAX bytes",
                        ));
                    };
                    // SAFETY: the text is valid for `length` bytes; SQLite copies it.
                    unsafe {
                        ffi::sqlite3_bind_text(
                            self.statement,
                            position,
                            text.as_ptr().cast(),
                            length,
                            ffi::SQLITE_TRANSIENT(),
                        )
                    }
                }
                Param::Blob(data) => {
                    let Ok(length) = c_int::try_from(data.len()) else {
                        return Err(DbError::new(
                            "OverflowError",
                            "BLOB longer than INT_MAX bytes",
                        ));
                    };
                    // SAFETY: the bytes are valid for `length` bytes and the pointer is
                    // never NULL (an empty slice has a dangling, non-NULL pointer, so
                    // `b""` binds an empty blob as the module binds it); SQLite copies
                    // them.
                    unsafe {
                        ffi::sqlite3_bind_blob(
                            self.statement,
                            position,
                            data.as_ptr().cast(),
                            length,
                            ffi::SQLITE_TRANSIENT(),
                        )
                    }
                }
            };
            if code != ffi::SQLITE_OK {
                return Err(last_error(self.db));
            }
        }
        Ok(())
    }

    /// Steps to the end and returns the rows; an error resets the statement first, as
    /// `_pysqlite_query_execute` does.
    fn rows(&self) -> DbResult<Vec<Vec<SqlValue>>> {
        let mut rows = Vec::new();
        loop {
            // SAFETY: the statement is prepared and bound.
            let code = unsafe { ffi::sqlite3_step(self.statement) };
            match code {
                ffi::SQLITE_ROW => rows.push(self.row()?),
                ffi::SQLITE_DONE => return Ok(rows),
                _ => {
                    self.reset();
                    return Err(last_error(self.db));
                }
            }
        }
    }

    /// `_pysqlite_fetch_one_row`: the columns of the current row.
    fn row(&self) -> DbResult<Vec<SqlValue>> {
        // SAFETY: the statement has a current row; the column pointers are read before
        // the next call on the statement.
        unsafe {
            let count = ffi::sqlite3_column_count(self.statement);
            let mut row = Vec::new();
            for column in 0..count {
                let value = match ffi::sqlite3_column_type(self.statement, column) {
                    ffi::SQLITE_NULL => SqlValue::Null,
                    ffi::SQLITE_INTEGER => {
                        SqlValue::Int(ffi::sqlite3_column_int64(self.statement, column))
                    }
                    ffi::SQLITE_FLOAT => {
                        SqlValue::Float(ffi::sqlite3_column_double(self.statement, column))
                    }
                    ffi::SQLITE_TEXT => {
                        let bytes = self.column_bytes(column, true);
                        match String::from_utf8(bytes) {
                            Ok(text) => SqlValue::Text(text),
                            Err(_) => {
                                return Err(DbError::unsupported(
                                    "a TEXT column of SQLite that is not UTF-8",
                                ));
                            }
                        }
                    }
                    _ => SqlValue::Blob(self.column_bytes(column, false)),
                };
                row.push(value);
            }
            Ok(row)
        }
    }

    /// The bytes of a text or blob column of the current row.
    ///
    /// # Safety
    ///
    /// The statement has a current row with the column.
    unsafe fn column_bytes(&self, column: c_int, text: bool) -> Vec<u8> {
        // SAFETY: as the caller guarantees; `sqlite3_column_bytes` is called after the
        // pointer, as SQLite documents, and the pointer is valid for that many bytes.
        unsafe {
            let data: *const u8 = if text {
                ffi::sqlite3_column_text(self.statement, column)
            } else {
                ffi::sqlite3_column_blob(self.statement, column).cast()
            };
            let length =
                usize::try_from(ffi::sqlite3_column_bytes(self.statement, column)).unwrap_or(0);
            if data.is_null() || length == 0 {
                return Vec::new();
            }
            std::slice::from_raw_parts(data, length).to_vec()
        }
    }
}

impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: the statement is prepared and finalized once.
        unsafe { ffi::sqlite3_finalize(self.statement) };
    }
}

/// `sqlite3.sqlite_version`: the version of the SQLite library.
pub fn sqlite_version() -> String {
    // SAFETY: `sqlite3_libversion` returns a static NUL-terminated text.
    unsafe { CStr::from_ptr(ffi::sqlite3_libversion()) }
        .to_string_lossy()
        .into_owned()
}
