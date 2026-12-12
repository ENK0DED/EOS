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
//! - `pendulum.parse` of `from_time` and `to_time`, any error as `ValueError: Invalid
//!   date/time format: <error>`; then `re.compile(regex)`. The time filters test the
//!   truth of the parsed values: a zero duration or interval filters nothing.
//! - Text mode (`open("r", encoding="utf-8")`, `readlines()`): strict UTF-8 decoded in
//!   chunks of 8192 bytes, so the position of a `UnicodeDecodeError` counts from the start
//!   of its chunk (with the bytes of a sequence the chunk before left open, also the
//!   start `ED A0..BF` of a surrogate, see `decode_step`); universal
//!   newlines; lines keep their `\n`.
//! - Tail mode: bytes from the end, a line at each `\n` with bytes before it, until
//!   `limit * 5` lines; the loop stops right after a whole line, so no line is cut, and
//!   the bytes left at the start of the file are a line only when the loop reaches them.
//!   Each line is decoded with `errors="ignore"`; `\r` stays in the line.
//! - Blank lines (`not line.strip()`) are skipped, lines `json.loads` refuses too.
//! - The filters look at the top-level keys `level`, `message` and `time`, which the lines
//!   loguru writes (`{"text": ..., "record": {...}}`) do not have: with a level, a substring
//!   or a truthy parsed time bound no loguru line matches (a zero duration or interval
//!   filters nothing); a regex that matches the empty string matches them all.
//! - `limit`: text mode stops after the first match that reaches it, so a limit of 0 or
//!   below returns one entry; tail mode then reads no line.
//!
//! `regex` is a pattern of Python's `re`. The port runs a subset of it on the `regex`
//! crate (see [`compile_user_regex`]); any other pattern is a typed
//! `NotImplementedError`, also the invalid ones (whose `re.error` is not ported).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use eos_time::error::{Kind, PyError, PyResult};
use eos_time::parsing::{self, Options, Value as Parsed};
use eos_time::pyint::BigInt;
use eos_time::timedelta::TimeDelta;
use eos_time::{pyre, pystr};
use regex::Regex;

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
    /// `regex`.
    pub regex: Option<&'a str>,
    /// `from_time`.
    pub from_time: Option<&'a str>,
    /// `to_time`.
    pub to_time: Option<&'a str>,
    /// `tail`.
    pub tail: bool,
}

impl Default for ReadOptions<'_> {
    fn default() -> Self {
        Self {
            limit: 100,
            level: None,
            contains: None,
            regex: None,
            from_time: None,
            to_time: None,
            tail: false,
        }
    }
}

/// [`ReadOptions::limit`] of a `limit` of Python's whole int range (the route takes an
/// unbounded int), saturated to `i64`.
///
/// The result cannot differ from Python's: `limit` enters only as `len(matched_logs) >=
/// limit` and `len(lines) < limit * 5`. Both lengths count lines of one file, at most
/// one per byte, and a file holds less than `2**63` bytes (`off_t`), so every limit of
/// `i64::MAX` and above reads and returns everything, and every limit of 0 and below
/// behaves as 0 does (one entry in text mode, no line in tail mode).
pub fn saturating_limit(limit: &BigInt) -> i64 {
    limit.to_i64().unwrap_or(if limit.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    })
}

/// The size of the chunks `TextIOWrapper` decodes (`_CHUNK_SIZE`).
const TEXT_CHUNK: usize = 8192;

/// The size of the blocks tail mode reads from the end.
const TAIL_BLOCK: u64 = 65_536;

/// The truth of an optional str argument (`if level:`).
fn given(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

fn not_supported(pattern: &str, why: &str) -> PyError {
    PyError::new(
        Kind::NotImplementedError,
        format!("re.compile({}) is not ported: {why}", pystr::repr(pattern)),
    )
}

/// The escapes of punctuation that mean the character in Python and in the `regex`
/// crate.
const ESCAPED_PUNCTUATION: &str = ".^$*+?{}[]()|\\-/";

/// `re.compile(pattern)` for the patterns whose `re.search` the port runs: literal
/// characters; `.`, `^`, `$`, `|`; groups `( )` and `(?: )`; the quantifiers `*`, `+`, `?`
/// (also lazy) after an atom; classes `[...]` with `^`, ranges and these escapes; the
/// escapes `\d`, `\s` (Python's Unicode sets, as [`pyre`] translates them), `\n`, `\t`,
/// `\r` and of `.^$*+?{}[]()|\-/`; a `$` only where it ends a top-level alternative
/// (`dollar_ends`). For these, Python and the translated pattern accept the same strings.
///
/// # Errors
///
/// `NotImplementedError` for any other pattern (braces, other escapes such as `\w` or
/// `\b`, other groups and flags, `[` or the set operators `&&`, `--`, `~~` in a class,
/// a quantifier without atom, a `$` with more pattern after it such as `a$\n`), including
/// the patterns Python refuses.
pub fn compile_user_regex(pattern: &str) -> PyResult<Regex> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let mut depth: usize = 0;
    // Whether the previous item can take a quantifier, and whether it is a quantifier.
    let mut atom = false;
    let mut quantified = false;
    let escape_ok =
        |c: char| ESCAPED_PUNCTUATION.contains(c) || matches!(c, 'd' | 's' | 'n' | 't' | 'r');
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let Some(&next) = chars.get(i + 1) else {
                    return Err(not_supported(pattern, "a trailing backslash"));
                };
                if !escape_ok(next) {
                    return Err(not_supported(pattern, "an escape outside the subset"));
                }
                i += 2;
                atom = true;
                quantified = false;
                continue;
            }
            '(' => {
                if chars.get(i + 1) == Some(&'?') {
                    if chars.get(i + 2) != Some(&':') {
                        return Err(not_supported(pattern, "a group other than (?:)"));
                    }
                    i += 2;
                }
                depth += 1;
                atom = false;
                quantified = false;
            }
            ')' => {
                if depth == 0 {
                    return Err(not_supported(pattern, "an unbalanced parenthesis"));
                }
                depth -= 1;
                atom = true;
                quantified = false;
            }
            '$' if !dollar_ends(&chars, i + 1, depth) => {
                return Err(not_supported(pattern, "a '$' with more pattern after it"));
            }
            '|' | '^' | '$' => {
                atom = false;
                quantified = false;
            }
            '*' | '+' | '?' => {
                if c == '?' && quantified {
                    // The lazy form of the quantifier before.
                    quantified = false;
                    atom = false;
                } else if !atom {
                    return Err(not_supported(pattern, "a quantifier without atom"));
                } else {
                    atom = false;
                    quantified = true;
                }
            }
            '{' | '}' => return Err(not_supported(pattern, "braces")),
            '[' => {
                i = check_class(&chars, i + 1, pattern, &escape_ok)?;
                atom = true;
                quantified = false;
                continue;
            }
            _ => {
                atom = true;
                quantified = false;
            }
        }
        i += 1;
    }
    if depth != 0 {
        return Err(not_supported(pattern, "an unbalanced parenthesis"));
    }
    pyre::compile(pattern, false, false)
}

/// Whether a `$` before `next` ends its top-level alternative: only `)` follow it up to
/// the end of the pattern or a `|` outside every group.
///
/// Python's `$` takes no character, so in `a$\n` the new line it matches before is matched
/// next; [`pyre`] translates `$` to `(?:\n?\z)`, which takes that new line (the `regex`
/// crate has no lookahead). Where nothing follows the `$` the two accept the same strings.
fn dollar_ends(chars: &[char], next: usize, depth: usize) -> bool {
    let mut depth = depth;
    for &c in &chars[next.min(chars.len())..] {
        match c {
            ')' if depth > 0 => depth -= 1,
            '|' => return depth == 0,
            _ => return false,
        }
    }
    true
}

/// Check a class body from `start` (after `[`); returns the index after its `]`.
fn check_class(
    chars: &[char],
    start: usize,
    pattern: &str,
    escape_ok: &dyn Fn(char) -> bool,
) -> PyResult<usize> {
    let mut i = start;
    if chars.get(i) == Some(&'^') {
        i += 1;
    }
    let mut first = true;
    // The last member, for a range.
    let mut previous: Option<char> = None;
    loop {
        let Some(&c) = chars.get(i) else {
            return Err(not_supported(pattern, "an unterminated class"));
        };
        match c {
            ']' if !first => return Ok(i + 1),
            '[' => return Err(not_supported(pattern, "'[' in a class")),
            '&' | '-' | '~' if chars.get(i + 1) == Some(&c) => {
                return Err(not_supported(pattern, "a set operator in a class"));
            }
            '\\' => {
                let Some(&next) = chars.get(i + 1) else {
                    return Err(not_supported(pattern, "an unterminated class"));
                };
                if !escape_ok(next) {
                    return Err(not_supported(pattern, "an escape outside the subset"));
                }
                if matches!(next, 'd' | 's') {
                    // `[\d-x]` is a bad range in Python.
                    if chars.get(i + 2) == Some(&'-') && chars.get(i + 3).is_some_and(|n| *n != ']')
                    {
                        return Err(not_supported(pattern, "a range from a category"));
                    }
                    previous = None;
                } else {
                    previous = Some(next);
                }
                i += 2;
            }
            '-' if previous.is_some() && chars.get(i + 1).is_some_and(|n| *n != ']') => {
                let lo = previous.unwrap_or(c);
                let (hi, width) = match chars.get(i + 1) {
                    Some('\\') => match chars.get(i + 2) {
                        Some(&e) if escape_ok(e) && !matches!(e, 'd' | 's' | 'n' | 't' | 'r') => {
                            (e, 3)
                        }
                        _ => return Err(not_supported(pattern, "a range to an escape")),
                    },
                    Some('[') => return Err(not_supported(pattern, "'[' in a class")),
                    Some(&h) => (h, 2),
                    None => return Err(not_supported(pattern, "an unterminated class")),
                };
                if hi < lo {
                    return Err(not_supported(pattern, "a reversed range"));
                }
                previous = None;
                i += width;
            }
            _ => {
                previous = Some(c);
                i += 1;
            }
        }
        first = false;
    }
}

/// The refusal of a filter on a `str` with a lone surrogate: `str.lower`, `re.search`
/// and `pendulum.parse` of such a text are not ported.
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

/// The type name `pendulum.parse` values have in a comparison.
fn parsed_name(value: &Parsed) -> &'static str {
    value.type_name()
}

/// `a < b` (`less`) or `a > b` of two values of `pendulum.parse`.
///
/// # Errors
///
/// `TypeError` between a date-time and a duration or interval (`'<' not supported between
/// instances of 'Duration' and 'DateTime'`), and between a naive and an aware date-time.
fn compare(a: &Parsed, b: &Parsed, less: bool) -> PyResult<bool> {
    let order = match (a, b) {
        (Parsed::DateTime(x), Parsed::DateTime(y)) => x.py_cmp(y)?,
        (Parsed::Duration(x), Parsed::Duration(y)) => x.td.cmp(&y.td),
        _ => {
            return Err(PyError::type_error(format!(
                "'{}' not supported between instances of '{}' and '{}'",
                if less { "<" } else { ">" },
                parsed_name(a),
                parsed_name(b)
            )));
        }
    };
    Ok(if less { order.is_lt() } else { order.is_gt() })
}

/// The filters of `read_file_log` (`matches_filters`).
struct Filters {
    level: Option<String>,
    contains: Option<String>,
    regex: Option<Regex>,
    from: Option<Parsed>,
    to: Option<Parsed>,
}

impl Filters {
    fn matches<V: JsonEntry>(&self, entry: &V) -> PyResult<bool> {
        if let Some(level) = &self.level {
            let name = match get(entry, "level")? {
                // `log.get("level", {})`: a missing level is an empty dict.
                None => None,
                Some(value) => get(value, "name")?,
            };
            // A name with a lone surrogate is unequal to every level.
            if name.and_then(JsonEntry::as_str) != Some(Ok(level.as_str())) {
                return Ok(false);
            }
        }
        if let Some(contains) = &self.contains {
            let text = match get(entry, "message")? {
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
        if let Some(regex) = &self.regex {
            let text = match get(entry, "message")? {
                None => "",
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| {
                        PyError::type_error(format!(
                            "expected string or bytes-like object, got '{}'",
                            value.type_name()
                        ))
                    })?
                    .map_err(|_| lone_surrogate("regex"))?,
            };
            if !regex.is_match(text) {
                return Ok(false);
            }
        }
        if self.from.is_some() || self.to.is_some() {
            // `log["time"]` and `pendulum.parse` inside `try: ... except Exception`.
            let Some(Some(time)) = entry.get("time") else {
                return Ok(false);
            };
            let text = match time.as_str() {
                None => return Ok(false),
                Some(text) => text.map_err(|_| lone_surrogate("from_time and to_time"))?,
            };
            let Ok(log_time) = parsing::parse(text, &Options::default()) else {
                return Ok(false);
            };
            if let Some(from) = &self.from
                && compare(&log_time, from, true)?
            {
                return Ok(false);
            }
            if let Some(to) = &self.to
                && compare(&log_time, to, false)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The truth of a value of `pendulum.parse` (`if from_dt or to_dt:`): a date-time is
/// true; a duration or interval is false when its `timedelta` part is zero (`P0D`,
/// `PT0S`, equal end points), whatever its months and years.
fn truthy(value: &Parsed) -> bool {
    match value {
        Parsed::DateTime(_) => true,
        Parsed::Duration(d) => d.td != TimeDelta::ZERO,
    }
}

/// `pendulum.parse(text)` of a time filter.
fn parse_filter_time(text: Option<&str>) -> PyResult<Option<Parsed>> {
    match given(text) {
        None => Ok(None),
        Some(text) => parsing::parse(text, &Options::default())
            .map(Some)
            .map_err(|e| PyError::value(format!("Invalid date/time format: {}", e.message))),
    }
}

/// `read_file_log(log_path, limit, level, contains, regex, from_time, to_time, tail)`.
///
/// # Errors
///
/// The `OSError` of `exists` (not the four it ignores), `FileNotFoundError` of a missing
/// file, `ValueError` of a time filter, `NotImplementedError` of a regex outside the
/// ported subset, the `OSError` of opening and reading (`IsADirectoryError`,
/// `PermissionError`), `UnicodeDecodeError` in text mode, the exceptions of `json.loads`
/// but `JSONDecodeError` (`RecursionError` too), and the errors of the filters on entries
/// of other shapes (`AttributeError` of a value that is no dict or whose message is no
/// str, `TypeError` of a regex on a message that is no str or of times that do not
/// compare). `NotImplementedError` where `contains`, `regex` or a time filter reads a str
/// with a lone surrogate.
pub fn read_file_log<J: JsonLoads>(
    fs: &Fs,
    log_path: &PyPath,
    options: &ReadOptions<'_>,
    json: &mut J,
) -> Result<Vec<J::Value>, ReadError> {
    if !fs.exists(log_path)? {
        return Err(PyError::new(Kind::FileNotFoundError, "Log file not found").into());
    }
    // Both bounds are parsed, in order, before the guards test their truth.
    let from = parse_filter_time(options.from_time)?.filter(truthy);
    let to = parse_filter_time(options.to_time)?.filter(truthy);
    let regex = given(options.regex).map(compile_user_regex).transpose()?;
    let filters = Filters {
        level: given(options.level).map(pystr::upper),
        contains: given(options.contains).map(pystr::lower),
        regex,
        from,
        to,
    };
    let lines = if options.tail {
        tail_lines(fs, log_path, options.limit)?
    } else {
        text_lines(fs, log_path)?
    };
    let mut matched = Vec::new();
    for line in &lines {
        if pystr::strip(line).is_empty() {
            continue;
        }
        let Some(entry) = json.loads(line)? else {
            continue;
        };
        if filters.matches(&entry)? {
            matched.push(entry);
            if i64::try_from(matched.len()).unwrap_or(i64::MAX) >= options.limit {
                break;
            }
        }
    }
    Ok(matched)
}

/// The position and text of the first error of decoding `data` as UTF-8, or the number
/// of bytes of a sequence left open at its end (`final_` false), as
/// `codecs.utf_8_decode(data, "strict", final_)`.
///
/// Not final, CPython leaves open what Rust also leaves open (`error_len()` is `None`),
/// and one thing more: `ED A0` to `ED BF` as the last two bytes, the start of a surrogate,
/// which is invalid (`unicode_decode_utf8`, "Truncated surrogate code in range
/// D800-DFFF"). Its error is raised with the next chunk, at the position of the `ED` in
/// that one, or at the end of the file.
fn decode_step(data: &[u8], final_: bool) -> PyResult<usize> {
    match std::str::from_utf8(data) {
        Ok(_) => Ok(0),
        Err(e) if e.error_len().is_none() && !final_ => Ok(data.len() - e.valid_up_to()),
        Err(e) if !final_ && matches!(data[e.valid_up_to()..], [0xED, 0xA0..=0xBF]) => Ok(2),
        Err(_) => pystr::decode_utf8(data).map(|_| 0),
    }
}

/// `open(path, "r", encoding="utf-8", newline=None).readlines()`.
fn text_lines(fs: &Fs, path: &PyPath) -> PyResult<Vec<String>> {
    let bytes = fs.read_bytes(path)?;
    // `TextIOWrapper` decodes the chunks of 8192 bytes `read1` returns; a sequence open
    // at the end of a chunk waits for the next one.
    let mut pending: usize = 0;
    let mut start = 0;
    while start < bytes.len() {
        let end = (start + TEXT_CHUNK).min(bytes.len());
        let from = start - pending;
        pending = decode_step(&bytes[from..end], false)?;
        start = end;
    }
    decode_step(&bytes[bytes.len() - pending..], true)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| PyError::new(Kind::UnicodeDecodeError, "invalid UTF-8"))?;
    let text = crate::pathlib::universal_newlines(text);
    Ok(text.split_inclusive('\n').map(str::to_owned).collect())
}

/// `bytes.decode("utf-8", errors="ignore")`.
fn decode_ignore(bytes: &[u8]) -> String {
    bytes.utf8_chunks().map(|chunk| chunk.valid()).collect()
}

/// The lines tail mode reads (`if tail:`), in file order.
fn tail_lines(fs: &Fs, path: &PyPath, limit: i64) -> PyResult<Vec<String>> {
    let os_path = fs.os_path(path);
    let error = |e: &io::Error| os_error(e, path.as_bytes());
    let mut file = File::open(&os_path).map_err(|e| error(&e))?;
    if file.metadata().map_err(|e| error(&e))?.is_dir() {
        return Err(error(&io::Error::from_raw_os_error(21)));
    }
    let end = file.seek(SeekFrom::End(0)).map_err(|e| error(&e))?;
    let wanted = i128::from(limit) * 5;
    let mut lines: Vec<String> = Vec::new();
    // The bytes of the line being read, last byte first.
    let mut buffer: Vec<u8> = Vec::new();
    let mut pointer = end;
    let mut block: Vec<u8> = Vec::new();
    'blocks: while pointer > 0 {
        let size = pointer.min(TAIL_BLOCK);
        let block_start = pointer - size;
        file.seek(SeekFrom::Start(block_start))
            .map_err(|e| error(&e))?;
        block.clear();
        block.resize(usize::try_from(size).unwrap_or(0), 0);
        file.read_exact(&mut block).map_err(|e| error(&e))?;
        for &byte in block.iter().rev() {
            if i128::try_from(lines.len()).unwrap_or(i128::MAX) >= wanted {
                break 'blocks;
            }
            pointer -= 1;
            if byte == b'\n' {
                if !buffer.is_empty() {
                    buffer.reverse();
                    lines.push(decode_ignore(&buffer));
                    buffer.clear();
                }
            } else {
                buffer.push(byte);
            }
        }
    }
    if !buffer.is_empty() {
        buffer.reverse();
        lines.push(decode_ignore(&buffer));
    }
    lines.reverse();
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_regex_subset() {
        for pattern in [
            "run",
            "^[A-Z][a-z]",
            r"\d|\s[a-z]+$",
            "a(?:b|c)*?d",
            "[]a-]",
            "[^\\]]",
            "a$|b",
            "(a$)|b",
            "((a$))",
            "[$]x",
        ] {
            assert!(compile_user_regex(pattern).is_ok(), "{pattern}");
        }
        for pattern in [
            r"\w", "a{2}", "(?i)a", "[[a]", "[a&&b]", "*a", "a**", "(a", "a)", r"\b", "[z-a]",
            r"[\d-x]", "a$\n", r"^a$\s", "a$[\n]", "a$$", "(a$|b)\n", "(a$)?",
        ] {
            let error = compile_user_regex(pattern).err();
            assert_eq!(
                error.map(|e| e.kind),
                Some(Kind::NotImplementedError),
                "{pattern}"
            );
        }
    }

    #[test]
    fn decode_ignore_drops_invalid_bytes() {
        assert_eq!(decode_ignore(b"a\xffb\xe2\x82"), "ab");
        assert_eq!(decode_ignore("é".as_bytes()), "é");
    }
}
