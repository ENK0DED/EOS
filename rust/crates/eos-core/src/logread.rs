//! `read_file_log` of `akkudoktoreos/core/logging.py`.
//!
//! The function reads lines of a log file, parses each with `json.loads` and keeps the
//! entries its filters accept. The JSON step is a seam ([`JsonLoads`], [`JsonEntry`]):
//! this crate has no `json.loads` (the port of eos-coremodel, `pyjson`, is built on the
//! values of eos-pydantic, which this branch does not have). A loader reports a str with
//! a lone surrogate as [`LoneSurrogate`] and its `RecursionError` as
//! [`ReadError::Recursion`]. Everything else is ported:
//!
//! - `log_path.exists()` with the errors `pathlib` raises, then `FileNotFoundError: Log
//!   file not found` (no errno).
//! - `to_datetime(bound, in_timezone=timezone or "UTC").timestamp()` of `from_time` and
//!   `to_time`, any error as `ValueError: Invalid date/time format: <error>`.
//! - Text mode (`open("r", encoding="utf-8", errors="replace")`): the lines one at a time,
//!   with universal newlines; they keep their `\n`.
//! - Tail mode: the lines from the end, read block by block and split at `\n`, until
//!   `limit` of them match; the entries come back in the order of the file. `json.loads`
//!   gets the bytes of the line: it drops a BOM and raises `UnicodeDecodeError` (a
//!   `ValueError`) for a line that is no UTF-8, which also escapes here.
//! - Blank lines (`not line.strip()`) are skipped, lines `json.loads` refuses and `null`
//!   too.
//! - The filters look at `level`, `message` and `time` of the entry's `record` (the lines
//!   loguru writes are `{"text": ..., "record": {...}}`), or of the entry itself without
//!   one. A `time` dict counts with its `timestamp`, another value with `to_datetime`.
//! - `limit`: at least one match is returned, also for a limit of 0 or below.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::pyint::BigInt;
use eos_time::pystr;

use eos_numeric::PyException;

use crate::pathlib::{Fs, PyPath, os_error};

/// A `str` of `json.loads` that holds a lone surrogate (`"\ud800"` in JSON), which a
/// Rust `str` cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoneSurrogate;

/// A value `json.loads` returns, as far as the filters look at it.
pub trait JsonEntry {
    /// `type(value).__name__` (`dict`, `list`, `str`, `int`, `float`, `bool`, `NoneType`).
    fn type_name(&self) -> &'static str;
    /// The text of a `str`, `None` for another value, `Some(Err(LoneSurrogate))` for a
    /// `str` with a lone surrogate.
    fn as_str(&self) -> Option<Result<&str, LoneSurrogate>>;
    /// `value.get(key)` of a dict: `Some(None)` when the key is missing; `None` when the
    /// value is no dict.
    fn get(&self, key: &str) -> Option<Option<&Self>>;
    /// The value as the input of `to_datetime` or `float`; `None` for a list or a dict,
    /// which neither takes.
    fn scalar(&self) -> Option<Input>;
    /// The filters accepted the entry and do not read it again.
    fn accept(&mut self) {}
}

/// An exception of `read_file_log`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// An exception of the classes of [`Kind`].
    Py(PyError),
    /// `RecursionError` of `json.loads` (a line nested deeper than CPython's C recursion
    /// limit), with its message.
    Recursion(String),
}

impl From<PyError> for ReadError {
    fn from(error: PyError) -> Self {
        Self::Py(error)
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Py(error) => f.write_str(&error.message),
            Self::Recursion(message) => f.write_str(message),
        }
    }
}

impl PyException for ReadError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Py(error) => error.kind.name(),
            Self::Recursion(_) => "RecursionError",
        }
    }

    fn cause(&self) -> Option<&dyn PyException> {
        match self {
            Self::Py(error) => error.cause(),
            Self::Recursion(_) => None,
        }
    }
}

/// `json.loads` of one line.
pub trait JsonLoads {
    /// The values it returns.
    type Value: JsonEntry;
    /// `json.loads(line)`: `Ok(None)` for a `JSONDecodeError`.
    ///
    /// # Errors
    ///
    /// The other exceptions of `json.loads` (`RecursionError`, `ValueError` of an int of
    /// too many digits), which `read_file_log` lets escape.
    fn loads(&mut self, line: &str) -> Result<Option<Self::Value>, ReadError>;
}

/// The arguments of `read_file_log` after `log_path`.
#[derive(Debug, Clone, Copy)]
pub struct ReadOptions<'a> {
    /// `limit` (default 100); a Python int beyond 64 bits through [`saturating_limit`].
    pub limit: i64,
    /// `level`.
    pub level: Option<&'a str>,
    /// `contains`.
    pub contains: Option<&'a str>,
    /// `from_time`.
    pub from_time: Option<&'a str>,
    /// `to_time`.
    pub to_time: Option<&'a str>,
    /// `tail`.
    pub tail: bool,
    /// `timezone`, the zone of bounds without a UTC offset.
    pub timezone: Option<&'a str>,
}

impl Default for ReadOptions<'_> {
    fn default() -> Self {
        Self {
            limit: 100,
            level: None,
            contains: None,
            from_time: None,
            to_time: None,
            tail: false,
            timezone: None,
        }
    }
}

/// [`ReadOptions::limit`] of a `limit` of Python's whole int range (the route takes an
/// unbounded int), saturated to `i64`.
///
/// The result cannot differ from Python's: `limit` enters only as `len(matched_logs) >=
/// limit`. The length counts lines of one file, at most one per byte, and a file holds
/// less than `2**63` bytes (`off_t`).
pub fn saturating_limit(limit: &BigInt) -> i64 {
    limit.to_i64().unwrap_or(if limit.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    })
}

/// The longest line that is read, without its line end. Python has no such limit, nor the
/// next one: they bound the memory of a request.
pub const MAX_LINE: usize = 1024 * 1024;

/// The number of lines, also blank ones, that one call reads.
pub const MAX_LINES: usize = 500_000;

/// Counts the lines read and checks [`MAX_LINE`] and [`MAX_LINES`].
#[derive(Default)]
struct Limits {
    lines: usize,
}

impl Limits {
    fn check_length(length: usize) -> PyResult<()> {
        if length > MAX_LINE {
            return Err(PyError::new(
                Kind::RuntimeError,
                format!("A line of the log file exceeds {MAX_LINE} bytes"),
            ));
        }
        Ok(())
    }

    fn count(&mut self) -> PyResult<()> {
        self.lines += 1;
        if self.lines > MAX_LINES {
            return Err(PyError::new(
                Kind::RuntimeError,
                format!("The log file exceeds {MAX_LINES} lines"),
            ));
        }
        Ok(())
    }
}

/// The size of the blocks tail mode reads from the end (`block_size`).
const TAIL_BLOCK: u64 = 65_536;

/// The truth of an optional str argument (`if level:`).
fn given(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

/// The refusal of a filter on a `str` with a lone surrogate: `str.lower` of
/// such a text is not ported.
fn lone_surrogate(filter: &str) -> PyError {
    PyError::new(
        Kind::NotImplementedError,
        format!("read_file_log is not ported for {filter} on a str with a lone surrogate"),
    )
}

/// `'<type>' object has no attribute '<name>'`.
fn no_attribute(type_name: &str, name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!("'{type_name}' object has no attribute '{name}'"),
    )
}

/// `entry.get(key, ...)`: the value, `None` when missing.
///
/// # Errors
///
/// `AttributeError` when the entry is no dict.
fn get<'v, V: JsonEntry>(entry: &'v V, key: &str) -> PyResult<Option<&'v V>> {
    entry
        .get(key)
        .ok_or_else(|| no_attribute(entry.type_name(), "get"))
}

/// The filters of `read_file_log` (`matches_filters`).
struct Filters<'a> {
    level: Option<String>,
    contains: Option<String>,
    from: Option<f64>,
    to: Option<f64>,
    zone: &'a str,
}

/// `to_datetime(value, in_timezone=zone).timestamp()`.
fn timestamp(value: &Input, zone: &str) -> PyResult<f64> {
    match to_datetime(
        value,
        &Input::None,
        &Input::Str(zone.to_owned()),
        false,
        false,
    )? {
        Formatted::Value(time) => time.timestamp(),
        // Only `as_string` gives a text.
        Formatted::Text(_) => Err(PyError::type_error("'str' object is not a date-time")),
    }
}

/// The POSIX timestamp of the `time` of a record; `None` where Python catches an
/// exception, which rejects the entry.
fn record_timestamp<V: JsonEntry>(time: Option<&V>, zone: &str) -> Option<f64> {
    let Some(time) = time else {
        // `rec.get("time")` of a record without time is None, and `to_datetime(None)` now.
        return timestamp(&Input::None, zone).ok();
    };
    // loguru serializes the time as {"repr": ..., "timestamp": ...}.
    let Some(member) = time.get("timestamp") else {
        return timestamp(&time.scalar()?, zone).ok();
    };
    match member?.scalar()? {
        Input::Bool(b) => Some(f64::from(b)),
        #[allow(clippy::cast_precision_loss)]
        Input::Int(i) => Some(i as f64),
        Input::BigInt(i) => i.to_f64().ok(),
        Input::Float(x) => Some(x),
        Input::Str(text) => pystr::float(&text).ok(),
        _ => None,
    }
}

impl Filters<'_> {
    fn matches<V: JsonEntry>(&self, entry: &V) -> PyResult<bool> {
        // Every line of the file sink is `{"text": ..., "record": {...}}`.
        let record = get(entry, "record")?.unwrap_or(entry);
        let message = get(record, "message")?;
        if let Some(level) = &self.level {
            let name = match get(record, "level")? {
                // `rec.get("level", {})`: a missing level is an empty dict.
                None => None,
                Some(value) => get(value, "name")?,
            };
            // A name with a lone surrogate is unequal to every level.
            if name.and_then(JsonEntry::as_str) != Some(Ok(level.as_str())) {
                return Ok(false);
            }
        }
        if let Some(contains) = &self.contains {
            let text = match message {
                None => "",
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| no_attribute(value.type_name(), "lower"))?
                    .map_err(|_| lone_surrogate("contains"))?,
            };
            if !pystr::lower(text).contains(contains.as_str()) {
                return Ok(false);
            }
        }
        if self.from.is_some() || self.to.is_some() {
            let Some(time) = record_timestamp(get(record, "time")?, self.zone) else {
                return Ok(false);
            };
            if self.from.is_some_and(|from| time < from) || self.to.is_some_and(|to| time > to) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// A time bound as a POSIX timestamp.
fn bound(text: Option<&str>, zone: &str) -> PyResult<Option<f64>> {
    given(text)
        .map(|text| timestamp(&Input::Str(text.to_owned()), zone))
        .transpose()
        .map_err(|e| PyError::value(format!("Invalid date/time format: {}", e.message)))
}

/// `read_file_log(log_path, limit, level, contains, from_time, to_time, tail, timezone)`.
///
/// # Errors
///
/// The `OSError` of `exists` (not the four it ignores), `FileNotFoundError` of a missing
/// file, `ValueError` of a time filter, the `OSError` of opening and reading
/// (`IsADirectoryError`, `PermissionError`), `UnicodeDecodeError` in tail mode, the
/// exceptions of `json.loads` but `JSONDecodeError` (`RecursionError` too), and
/// `AttributeError` for an entry, a record or a level that is no dict, or with `contains`
/// a message that is no str. `NotImplementedError` where `contains` reads a str with a
/// lone surrogate.
pub fn read_file_log<J: JsonLoads>(
    fs: &Fs,
    log_path: &PyPath,
    options: &ReadOptions<'_>,
    json: &mut J,
) -> Result<Vec<J::Value>, ReadError> {
    if !fs.exists(log_path)? {
        return Err(PyError::new(Kind::FileNotFoundError, "Log file not found").into());
    }
    let zone = given(options.timezone).unwrap_or("UTC");
    let from = bound(options.from_time, zone)?;
    let to = bound(options.to_time, zone)?;
    let filters = Filters {
        level: given(options.level).map(pystr::upper),
        contains: given(options.contains).map(pystr::lower),
        from,
        to,
        zone,
    };
    let mut matched = Vec::new();
    let mut read = |line: &str| -> Result<bool, ReadError> {
        if let Some(mut entry) = json.loads(line)?
            // `null` is None, as a line that is no JSON.
            && entry.type_name() != "NoneType"
            && filters.matches(&entry)?
        {
            entry.accept();
            matched.push(entry);
        }
        Ok(i64::try_from(matched.len()).unwrap_or(i64::MAX) >= options.limit.max(1))
    };
    if options.tail {
        for_lines_reverse(fs, log_path, &mut read)?;
        matched.reverse();
    } else {
        for_text_lines(fs, log_path, &mut read)?;
    }
    Ok(matched)
}

/// Open a file to read, with its size: what is written to a log in use after that is not
/// read. A folder is an `IsADirectoryError`.
fn open(fs: &Fs, path: &PyPath) -> PyResult<(File, u64)> {
    let error = |e: &io::Error| os_error(e, path.as_bytes());
    let file = File::open(fs.os_path(path)).map_err(|e| error(&e))?;
    let metadata = file.metadata().map_err(|e| error(&e))?;
    if metadata.is_dir() {
        return Err(error(&io::Error::from_raw_os_error(21)));
    }
    Ok((file, metadata.len()))
}

/// The lines of `open(path, "r", encoding="utf-8", errors="replace")` that are not blank,
/// until `read` returns true.
fn for_text_lines(
    fs: &Fs,
    path: &PyPath,
    read: &mut dyn FnMut(&str) -> Result<bool, ReadError>,
) -> Result<(), ReadError> {
    let (file, size) = open(fs, path)?;
    let mut file = BufReader::new(file.take(size));
    let mut bytes = Vec::new();
    let mut limits = Limits::default();
    loop {
        bytes.clear();
        let count = file
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|e| os_error(&e, path.as_bytes()))?;
        if count == 0 {
            return Ok(());
        }
        Limits::check_length(count - usize::from(bytes.ends_with(b"\n")))?;
        // A `\n` ends every open sequence, so decoding by lines is decoding the file.
        let text = String::from_utf8_lossy(&bytes);
        let text = crate::pathlib::universal_newlines(&text);
        for line in text.split_inclusive('\n') {
            limits.count()?;
            if !pystr::strip(line).is_empty() && read(line)? {
                return Ok(());
            }
        }
    }
}

/// Whether `bytes.strip()` leaves nothing.
fn is_blank(line: &[u8]) -> bool {
    line.iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C))
}

/// The text `json.loads` decodes from the bytes of a line: a BOM is dropped. A line that
/// begins like UTF-16 or UTF-32 (a NUL among its first bytes, left by a crash of the
/// machine) stays UTF-8 text here, which is no JSON; Python may raise instead.
fn json_text(line: &[u8]) -> PyResult<String> {
    pystr::decode_utf8(line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line))
}

/// `_iter_lines_reverse`: the lines that are not blank from the last to the first, until
/// `read` returns true.
fn for_lines_reverse(
    fs: &Fs,
    path: &PyPath,
    read: &mut dyn FnMut(&str) -> Result<bool, ReadError>,
) -> Result<(), ReadError> {
    let error = |e: io::Error| os_error(&e, path.as_bytes());
    let (mut file, mut position) = open(fs, path)?;
    let mut limits = Limits::default();
    // The first bytes of the line begun in the blocks read, the last block first.
    let mut rest: Vec<Vec<u8>> = Vec::new();
    let mut line = |parts: &mut Vec<Vec<u8>>| -> Result<bool, ReadError> {
        Limits::check_length(parts.iter().map(Vec::len).sum())?;
        let line: Vec<u8> = parts.drain(..).rev().flatten().collect();
        Ok(!is_blank(&line) && read(&json_text(&line)?)?)
    };
    while position > 0 {
        let size = position.min(TAIL_BLOCK);
        position -= size;
        file.seek(SeekFrom::Start(position)).map_err(error)?;
        let mut block = vec![0; usize::try_from(size).unwrap_or(0)];
        file.read_exact(&mut block).map_err(error)?;
        while let Some(newline) = block.iter().rposition(|b| *b == b'\n') {
            limits.count()?;
            rest.push(block.split_off(newline + 1));
            block.pop();
            if line(&mut rest)? {
                return Ok(());
            }
        }
        rest.push(block);
        Limits::check_length(rest.iter().map(Vec::len).sum())?;
    }
    line(&mut rest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Line;

    impl JsonEntry for Line {
        fn type_name(&self) -> &'static str {
            "dict"
        }
        fn as_str(&self) -> Option<Result<&str, LoneSurrogate>> {
            None
        }
        fn get(&self, _: &str) -> Option<Option<&Self>> {
            Some(None)
        }
        fn scalar(&self) -> Option<Input> {
            None
        }
    }

    /// Writes a line to the log for each one that is read.
    struct Busy(File);

    impl JsonLoads for Busy {
        type Value = Line;
        fn loads(&mut self, _: &str) -> Result<Option<Line>, ReadError> {
            io::Write::write_all(&mut self.0, b"{}\n").expect("a line");
            Ok(Some(Line))
        }
    }

    #[test]
    fn a_log_in_use_is_read_up_to_its_size_at_the_start() {
        let path = std::env::temp_dir().join(format!("eos-logread-{}.log", std::process::id()));
        for tail in [false, true] {
            std::fs::write(&path, "{}\n".repeat(3)).expect("a log");
            let log = File::options().append(true).open(&path).expect("the log");
            let options = ReadOptions {
                limit: 1000,
                tail,
                ..ReadOptions::default()
            };
            let name = PyPath::new(path.to_string_lossy().into_owned());
            let read = read_file_log(&Fs::new("/"), &name, &options, &mut Busy(log));
            assert_eq!(read.map(|lines| lines.len()), Ok(3), "tail {tail}");
        }
        std::fs::remove_file(path).expect("removed");
    }
}
