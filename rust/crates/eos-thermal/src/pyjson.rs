//! `json.loads` and `json.dumps(obj, indent=n)` of CPython 3.13, for the absence file of
//! `thermal/thermalabsences.py`.
//!
//! [`loads`] reads a text as the C scanner of `_json` does (`strict=True`): the messages and
//! positions of `json.JSONDecodeError` (positions count code points), `NaN`, `Infinity` and
//! `-Infinity`, duplicate keys (the last value at the place of the first key), ints of any
//! size up to the default limit of 4300 digits (`sys.get_int_max_str_digits()`), and the
//! `RecursionError` of nesting deeper than [`MAX_DEPTH`]. The parser keeps its own stack, so
//! no input nests calls of this crate.
//!
//! A string with a lone surrogate (`"\ud800"`), which Python reads, is no Rust string: it is
//! the typed error [`LONE_SURROGATE`].
//!
//! [`dumps_indented`] writes as `json.dumps(obj, indent=n)` with `ensure_ascii=True`.

use eos_pydantic::value::{Dict, Int, Value};
use num_bigint::BigInt;

use crate::error::Error;

/// The deepest nesting of arrays and objects `json.loads` reads when called from Python code
/// (CPython 3.13: the C recursion limit of 10000 less the calls on the way to the scanner);
/// one level more raises `RecursionError`. The golden case `thermalabsences/store` records
/// both sides.
pub const MAX_DEPTH: usize = 9998;

/// The most digits of an int `int(text)` converts (`sys.get_int_max_str_digits()`).
const MAX_INT_DIGITS: usize = 4300;

/// The class of the typed error for a lone surrogate in a JSON string.
pub const LONE_SURROGATE: &str = "LoneSurrogateError";

/// `json.loads(text)`.
///
/// # Errors
///
/// `JSONDecodeError` (a `ValueError`) with CPython's message and position; `ValueError` for an
/// int of more than 4300 digits; `RecursionError` beyond [`MAX_DEPTH`]; [`LONE_SURROGATE`].
pub fn loads(text: &str) -> Result<Value, Error> {
    let chars: Vec<char> = text.chars().collect();
    let mut scanner = Scanner {
        s: &chars,
        lone: std::cell::Cell::new(None),
    };
    if chars.first() == Some(&'\u{feff}') {
        return Err(scanner.decode_error("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let start = scanner.skip_ws(0);
    let (value, end) = scanner.scan(start)?;
    let end = scanner.skip_ws(end);
    if end != chars.len() {
        return Err(scanner.decode_error("Extra data", end));
    }
    if let Some(point) = scanner.lone.get() {
        return Err(Error::Other {
            class: LONE_SURROGATE,
            message: format!(
                "the JSON text holds the lone surrogate \\u{point:04x}, which Python reads and \
                 Rust text cannot hold"
            ),
        });
    }
    Ok(value)
}

/// A container being read.
enum Frame {
    Array(Vec<Value>),
    Object(Dict, String),
}

/// A scan step that found no value at a position (`StopIteration(idx)` of the scanner).
enum Scan {
    Error(Error),
    NoValue(usize),
}

impl From<Error> for Scan {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

struct Scanner<'a> {
    s: &'a [char],
    /// The first lone surrogate read.
    lone: std::cell::Cell<Option<u32>>,
}

impl Scanner<'_> {
    fn at(&self, index: usize) -> Option<char> {
        self.s.get(index).copied()
    }

    fn skip_ws(&self, mut index: usize) -> usize {
        while matches!(self.at(index), Some(' ' | '\t' | '\n' | '\r')) {
            index += 1;
        }
        index
    }

    /// `JSONDecodeError(message, doc, pos)`: `"{message}: line {l} column {c} (char {pos})"`.
    fn decode_error(&self, message: &str, pos: usize) -> Error {
        let before = &self.s[..pos.min(self.s.len())];
        let line = before.iter().filter(|&&c| c == '\n').count() + 1;
        let column = match before.iter().rposition(|&c| c == '\n') {
            Some(newline) => pos - newline,
            None => pos + 1,
        };
        Error::Other {
            class: "JSONDecodeError",
            message: format!("{message}: line {line} column {column} (char {pos})"),
        }
    }

    fn matches(&self, index: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(offset, c)| self.at(index + offset) == Some(c))
    }

    /// `raw_decode` of the scanner at `start`: the value and the index after it.
    fn scan(&mut self, start: usize) -> Result<(Value, usize), Error> {
        match self.scan_nested(start) {
            Ok(done) => Ok(done),
            Err(Scan::Error(error)) => Err(error),
            Err(Scan::NoValue(index)) => Err(self.decode_error("Expecting value", index)),
        }
    }

    fn scan_nested(&mut self, start: usize) -> Result<(Value, usize), Scan> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut index = start;
        loop {
            // One value at `index`, or a container opened on the stack.
            let (mut value, mut next) = match self.at(index) {
                None => return Err(Scan::NoValue(index)),
                Some('"') => self.scan_string(index + 1)?,
                Some(open @ ('{' | '[')) => {
                    if stack.len() >= MAX_DEPTH {
                        let what = if open == '{' { "object" } else { "array" };
                        return Err(Scan::Error(Error::Other {
                            class: "RecursionError",
                            message: format!(
                                "maximum recursion depth exceeded while decoding a JSON {what} \
                                 from a unicode string"
                            ),
                        }));
                    }
                    let inner = self.skip_ws(index + 1);
                    if open == '[' {
                        if self.at(inner) == Some(']') {
                            (Value::List(Vec::new()), inner + 1)
                        } else {
                            stack.push(Frame::Array(Vec::new()));
                            index = inner;
                            continue;
                        }
                    } else if self.at(inner) == Some('}') {
                        (Value::Dict(Dict::new()), inner + 1)
                    } else {
                        let (key, after) = self.scan_key(inner)?;
                        stack.push(Frame::Object(Dict::new(), key));
                        index = after;
                        continue;
                    }
                }
                Some('n') if self.matches(index, "null") => (Value::None, index + 4),
                Some('t') if self.matches(index, "true") => (Value::Bool(true), index + 4),
                Some('f') if self.matches(index, "false") => (Value::Bool(false), index + 5),
                Some('N') if self.matches(index, "NaN") => (Value::Float(f64::NAN), index + 3),
                Some('I') if self.matches(index, "Infinity") => {
                    (Value::Float(f64::INFINITY), index + 8)
                }
                Some('-') if self.matches(index, "-Infinity") => {
                    (Value::Float(f64::NEG_INFINITY), index + 9)
                }
                Some(_) => self.scan_number(index)?,
            };
            // Close the containers the value completes.
            loop {
                let Some(frame) = stack.last_mut() else {
                    return Ok((value, next));
                };
                let after = self.skip_ws(next);
                let close = match frame {
                    Frame::Array(items) => {
                        items.push(value);
                        ']'
                    }
                    Frame::Object(dict, key) => {
                        dict.insert(Value::Str(std::mem::take(key)), value);
                        '}'
                    }
                };
                if self.at(after) == Some(close) {
                    value = match stack.pop() {
                        Some(Frame::Array(items)) => Value::List(items),
                        Some(Frame::Object(dict, _)) => Value::Dict(dict),
                        None => Value::None,
                    };
                    next = after + 1;
                    continue;
                }
                if self.at(after) != Some(',') {
                    return Err(self.decode_error("Expecting ',' delimiter", after).into());
                }
                let item = self.skip_ws(after + 1);
                if self.at(item) == Some(close) {
                    let message = if close == ']' {
                        "Illegal trailing comma before end of array"
                    } else {
                        "Illegal trailing comma before end of object"
                    };
                    return Err(self.decode_error(message, after).into());
                }
                index = item;
                if let Some(Frame::Object(_, key)) = stack.last_mut() {
                    let (name, value_at) = self.scan_key(item)?;
                    *key = name;
                    index = value_at;
                }
                break;
            }
        }
    }

    /// A key at `index`, its `:` and the whitespace after it: the key and the index of the
    /// value.
    fn scan_key(&self, index: usize) -> Result<(String, usize), Scan> {
        if self.at(index) != Some('"') {
            return Err(self
                .decode_error("Expecting property name enclosed in double quotes", index)
                .into());
        }
        let (key, after) = self.scan_string(index + 1)?;
        let Value::Str(key) = key else {
            return Err(Scan::NoValue(index));
        };
        let colon = self.skip_ws(after);
        if self.at(colon) != Some(':') {
            return Err(self.decode_error("Expecting ':' delimiter", colon).into());
        }
        Ok((key, self.skip_ws(colon + 1)))
    }

    /// Four hex digits at `index` as a code unit.
    fn hex4(&self, index: usize) -> Option<u32> {
        let mut unit = 0;
        for offset in 0..4 {
            unit = unit * 16 + self.at(index + offset)?.to_digit(16)?;
        }
        Some(unit)
    }

    /// `scanstring(s, begin)`: `begin` is the index after the opening quote.
    fn scan_string(&self, begin: usize) -> Result<(Value, usize), Scan> {
        let len = self.s.len();
        let unterminated = || self.decode_error("Unterminated string starting at", begin - 1);
        let mut out = String::new();
        let mut next = begin;
        loop {
            let Some(c) = self.at(next) else {
                return Err(unterminated().into());
            };
            match c {
                '"' => return Ok((Value::Str(out), next + 1)),
                '\\' => {}
                c if u32::from(c) <= 0x1f => {
                    return Err(self
                        .decode_error("Invalid control character at", next)
                        .into());
                }
                c => {
                    out.push(c);
                    next += 1;
                    continue;
                }
            }
            next += 1;
            let Some(escape) = self.at(next) else {
                return Err(unterminated().into());
            };
            if escape != 'u' {
                out.push(match escape {
                    '"' => '"',
                    '\\' => '\\',
                    '/' => '/',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    _ => return Err(self.decode_error("Invalid \\escape", next - 1).into()),
                });
                next += 1;
                continue;
            }
            let digits = next + 1;
            let end = digits + 4;
            let invalid = |at: usize| Scan::from(self.decode_error("Invalid \\uXXXX escape", at));
            if end >= len {
                return Err(invalid(next));
            }
            let unit = self.hex4(digits).ok_or_else(|| invalid(next))?;
            next = end;
            let mut point = unit;
            if (0xd800..0xdc00).contains(&unit)
                && end + 6 < len
                && self.at(end) == Some('\\')
                && self.at(end + 1) == Some('u')
            {
                let low = self.hex4(end + 2).ok_or_else(|| invalid(end + 1))?;
                if (0xdc00..0xe000).contains(&low) {
                    point = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                    next = end + 6;
                }
            }
            match char::from_u32(point) {
                Some(c) => out.push(c),
                None => {
                    // Python reads on; a later error of the text comes first.
                    self.lone.set(self.lone.get().or(Some(point)));
                    out.push(char::REPLACEMENT_CHARACTER);
                }
            }
        }
    }

    /// `_match_number_unicode` at `start`.
    fn scan_number(&self, start: usize) -> Result<(Value, usize), Scan> {
        let len = self.s.len();
        let digit = |index: usize| self.at(index).is_some_and(|c| c.is_ascii_digit());
        let mut index = start;
        if self.at(index) == Some('-') {
            index += 1;
        }
        match self.at(index) {
            Some('1'..='9') => {
                index += 1;
                while digit(index) {
                    index += 1;
                }
            }
            Some('0') => index += 1,
            _ => return Err(Scan::NoValue(start)),
        }
        let mut is_float = false;
        if index + 1 < len && self.at(index) == Some('.') && digit(index + 1) {
            is_float = true;
            index += 2;
            while digit(index) {
                index += 1;
            }
        }
        if index + 1 < len && matches!(self.at(index), Some('e' | 'E')) {
            let e_start = index;
            index += 1;
            if index + 1 < len && matches!(self.at(index), Some('-' | '+')) {
                index += 1;
            }
            while digit(index) {
                index += 1;
            }
            if digit(index - 1) {
                is_float = true;
            } else {
                index = e_start;
            }
        }
        let text: String = self.s[start..index].iter().collect();
        if is_float {
            let float = text.parse::<f64>().map_err(|_| Scan::NoValue(start))?;
            return Ok((Value::Float(float), index));
        }
        let digits = text.trim_start_matches('-').len();
        if digits > MAX_INT_DIGITS {
            return Err(Error::value(format!(
                "Exceeds the limit ({MAX_INT_DIGITS} digits) for integer string conversion: \
                 value has {digits} digits; use sys.set_int_max_str_digits() to increase the \
                 limit"
            ))
            .into());
        }
        let int = match text.parse::<i64>() {
            Ok(small) => Int::Small(small),
            Err(_) => Int::from_big(text.parse::<BigInt>().map_err(|_| Scan::NoValue(start))?),
        };
        Ok((Value::Int(int), index))
    }
}

/// `json.dumps(value, indent=indent)` (`ensure_ascii=True`, `allow_nan=True`).
///
/// The writer keeps the open containers on a stack of its own, so any depth the reader
/// accepts ([`MAX_DEPTH`]) is written without recursion, as Python writes it.
///
/// # Errors
///
/// `TypeError` for a value JSON cannot write, as `json.dumps` raises it, and for a key that is
/// not a string (the absence file has none).
pub fn dumps_indented(value: &Value, indent: usize) -> Result<String, Error> {
    let mut out = String::new();
    let mut stack: Vec<Open<'_>> = Vec::new();
    let mut pending = Some(value);
    loop {
        if let Some(value) = pending.take() {
            match value {
                Value::List(items) | Value::Tuple(items) if !items.is_empty() => {
                    out.push('[');
                    stack.push(Open {
                        items: Items::List(items.iter()),
                        written: false,
                    });
                }
                Value::Dict(dict) if !dict.is_empty() => {
                    out.push('{');
                    stack.push(Open {
                        items: Items::Dict(dict.iter().collect::<Vec<_>>().into_iter()),
                        written: false,
                    });
                }
                scalar => write_scalar(&mut out, scalar)?,
            }
        }
        // The children of the innermost container stand at the depth of the stack.
        let level = stack.len();
        let Some(open) = stack.last_mut() else {
            break;
        };
        let (next, close) = match &mut open.items {
            Items::List(items) => (items.next().map(|item| (None, item)), ']'),
            Items::Dict(entries) => (entries.next().map(|(key, item)| (Some(key), item)), '}'),
        };
        let Some((key, item)) = next else {
            stack.pop();
            newline(&mut out, indent, level - 1);
            out.push(close);
            continue;
        };
        if open.written {
            out.push(',');
        }
        open.written = true;
        newline(&mut out, indent, level);
        if let Some(key) = key {
            let Value::Str(key) = key else {
                return Err(Error::Type(format!(
                    "keys must be str, int, float, bool or None, not {}",
                    key.type_name()
                )));
            };
            write_str(&mut out, key);
            out.push_str(": ");
        }
        pending = Some(item);
    }
    Ok(out)
}

/// An open container of [`dumps_indented`].
struct Open<'a> {
    /// The items not written yet.
    items: Items<'a>,
    /// An item has been written, so the next one follows a comma.
    written: bool,
}

/// The items of an open list, or the entries of an open dict.
enum Items<'a> {
    List(std::slice::Iter<'a, Value>),
    Dict(std::vec::IntoIter<(&'a Value, &'a Value)>),
}

fn newline(out: &mut String, indent: usize, level: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', indent * level));
}

/// A value that is no container, or an empty one.
fn write_scalar(out: &mut String, value: &Value) -> Result<(), Error> {
    match value {
        Value::None => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(int) => out.push_str(&int.to_string()),
        Value::Float(float) if float.is_nan() => out.push_str("NaN"),
        Value::Float(float) if float.is_infinite() => {
            out.push_str(if *float > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            });
        }
        Value::Float(_) => out.push_str(&value.repr()),
        Value::Str(text) => write_str(out, text),
        Value::List(_) | Value::Tuple(_) => out.push_str("[]"),
        Value::Dict(_) => out.push_str("{}"),
        other => {
            return Err(Error::Type(format!(
                "Object of type {} is not JSON serializable",
                other.type_name()
            )));
        }
    }
    Ok(())
}

/// `py_encode_basestring_ascii`: `"` and `\` escaped, `\n`, `\r`, `\t`, `\b` and `\f` by
/// name, every other character outside ` `..`~` as `\uxxxx` (astral ones as a surrogate pair).
fn write_str(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str) -> String {
        match loads(text) {
            Ok(value) => format!("ok {}", value.repr()),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn errors_as_cpython_gives_them() {
        // From CPython 3.13 (`/var/tmp/eos-w20/work/probe2.py`).
        assert_eq!(message("[1,"), "Expecting value: line 1 column 4 (char 3)");
        assert_eq!(
            message("[1"),
            "Expecting ',' delimiter: line 1 column 3 (char 2)"
        );
        assert_eq!(
            message("{\"a\":1 ,}"),
            "Illegal trailing comma before end of object: line 1 column 8 (char 7)"
        );
        assert_eq!(
            message("{\"a\":1,,\"b\":2}"),
            "Expecting property name enclosed in double quotes: line 1 column 8 (char 7)"
        );
        assert_eq!(message("1e+"), "Extra data: line 1 column 2 (char 1)");
        assert_eq!(
            message("\"\\ud800\\u12\""),
            "Invalid \\uXXXX escape: line 1 column 9 (char 8)"
        );
        assert_eq!(message("\"\\uD834\\uDD1E\""), "ok '\u{1d11e}'");
        assert_eq!(message("-NaN"), "Expecting value: line 1 column 1 (char 0)");
        assert_eq!(
            message("\n\n [x"),
            "Expecting value: line 3 column 3 (char 4)"
        );
    }

    #[test]
    fn nesting_stops_at_the_limit_without_recursion() {
        let run = || {
            let deep = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            let fits = loads(&deep(MAX_DEPTH)).is_ok();
            let beyond = loads(&deep(MAX_DEPTH + 1)).err().map(|e| e.to_string());
            (fits, beyond)
        };
        let handle = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(run)
            .map(std::thread::JoinHandle::join);
        let Ok(Ok((fits, beyond))) = handle else {
            panic!("the thread failed");
        };
        assert!(fits);
        assert_eq!(
            beyond,
            Some(
                "maximum recursion depth exceeded while decoding a JSON array from a unicode \
                 string"
                    .to_owned()
            )
        );
    }

    #[test]
    fn dumps_writes_deep_nesting_without_recursion() {
        // 9,000 arrays around `0`, indent 0: Python returns 36,001 characters.
        let depth = 9000;
        let run = move || {
            let text = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            loads(&text).and_then(|value| dumps_indented(&value, 0))
        };
        let handle = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(run)
            .map(std::thread::JoinHandle::join);
        let Ok(Ok(Ok(written))) = handle else {
            panic!("the thread failed");
        };
        let expected = format!("{}0{}", "[\n".repeat(depth), "\n]".repeat(depth));
        assert_eq!(written.len(), 36_001);
        assert_eq!(written, expected);
    }

    #[test]
    fn dumps_escape_as_ensure_ascii() -> Result<(), Error> {
        let value = loads("{\"a\": [\"\u{e9}\u{7f}\u{1f600}\", null], \"b\": [], \"c\": {}}")?;
        assert_eq!(
            dumps_indented(&value, 1)?,
            "{\n \"a\": [\n  \"\\u00e9\\u007f\\ud83d\\ude00\",\n  null\n ],\n \"b\": [],\n \"c\": {}\n}"
        );
        Ok(())
    }
}
