//! `json.loads` of Python 3.13 for a `str`: `Lib/json/__init__.py:loads`,
//! `Lib/json/decoder.py:JSONDecoder.decode` and the C scanner `Modules/_json.c`
//! (`scan_once_unicode`, `_parse_object_unicode`, `_parse_array_unicode`,
//! `scanstring_unicode`, `_match_number_unicode`), which CPython uses in place of the pure
//! Python scanner.
//!
//! pydantic-settings decodes the value of a complex field with `json.loads`
//! (`sources/base.py:decode_complex_value`) and reads a JSON configuration file with it
//! (`sources/providers/json.py:_read_file`); pydantic's own JSON reader (jiter, in
//! `eos-pydantic`) has other rules and messages.
//!
//! Positions count code points, as Python's do. Duplicate keys keep the place of the first
//! and the value of the last. `NaN`, `Infinity` and `-Infinity` are floats. An int of more
//! than 4300 digits raises `ValueError` (the default limit,
//! `sys.int_info.default_max_str_digits`).

use std::fmt;

use eos_pydantic::value::{Dict, Int, Value};
use num_bigint::BigInt;

/// The most arrays and objects `json.loads` nests when a script calls it at its top level:
/// the C scanner counts each level with `Py_EnterRecursiveCall`, whose budget
/// (`Py_C_RECURSION_LIMIT`, 10000) the C frames of the caller have used some of, two for
/// such a script (measured: 9998 levels decode, 9999 raise). A caller deeper in C frames,
/// as EOS and the recorder are, has fewer, so the exact limit depends on the caller and is
/// outside parity. Every caller decodes 9000 levels and raises for 10000 (case
/// `settings/sources/pyjson/loads`); see `rust/PORTING.md`.
pub const MAX_DEPTH: usize = 9998;

/// The digits an `int` may have (`sys.int_info.default_max_str_digits`).
const MAX_STR_DIGITS: usize = 4300;

/// What `json.loads` raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonError {
    /// `json.JSONDecodeError` (a `ValueError`): the message, the document and the position.
    Decode {
        /// The message without the position (`Expecting value`).
        msg: String,
        /// The full message: `msg: line L column C (char P)`.
        message: String,
    },
    /// `ValueError` of an int of more than 4300 digits.
    IntDigits(String),
    /// `RecursionError` beyond [`MAX_DEPTH`] levels.
    Recursion(String),
    /// The value Python returns holds a lone surrogate (`"\ud800"`, `"\udc00"`, a high one
    /// that no low one follows) in a key or a string, which a Rust `String` cannot hold.
    /// Raised only after the whole document was decoded: a syntax error comes first, and a
    /// string that a later duplicate key replaces is no reason.
    LoneSurrogate,
}

impl JsonError {
    /// Returns whether Python's exception is a `ValueError` (`JSONDecodeError` included).
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        matches!(self, Self::Decode { .. } | Self::IntDigits(_))
    }
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode { message, .. } => f.write_str(message),
            Self::IntDigits(message) | Self::Recursion(message) => f.write_str(message),
            Self::LoneSurrogate => f.write_str("a lone surrogate cannot be held by a Rust string"),
        }
    }
}

impl std::error::Error for JsonError {}

impl eos_numeric::PyException for JsonError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Decode { .. } => "JSONDecodeError",
            Self::IntDigits(_) => "ValueError",
            Self::Recursion(_) => "RecursionError",
            Self::LoneSurrogate => "LoneSurrogate",
        }
    }
}

/// `JSONDecodeError(msg, doc, pos)` (`Lib/json/decoder.py:JSONDecodeError.__init__`).
fn decode_error(msg: &str, doc: &[char], pos: usize) -> JsonError {
    let before = &doc[..pos];
    let lineno = before.iter().filter(|&&c| c == '\n').count() + 1;
    let colno = match before.iter().rposition(|&c| c == '\n') {
        Some(newline) => pos - newline,
        None => pos + 1,
    };
    JsonError::Decode {
        msg: msg.to_owned(),
        message: format!("{msg}: line {lineno} column {colno} (char {pos})"),
    }
}

/// Why `scan_once` stopped.
enum Stop {
    /// `StopIteration(idx)`: no value starts at `idx`.
    Iteration(usize),
    /// Another exception.
    Raised(JsonError),
}

impl From<JsonError> for Stop {
    fn from(error: JsonError) -> Self {
        Self::Raised(error)
    }
}

/// `json.loads(text)` for a `str`.
///
/// A lone surrogate is decoded as Python decodes it, as far as the outcome goes: the first
/// pass stops at one; a second pass decodes the whole document with each lone surrogate
/// marked, so its errors come first, and looks for a mark in the result; where none is
/// left, a third pass decodes with the lone surrogates dropped.
///
/// # Errors
///
/// `JSONDecodeError`, `ValueError` of a too long int, `RecursionError`, or
/// [`JsonError::LoneSurrogate`] where the result holds a lone surrogate.
pub fn loads(text: &str) -> Result<Value, JsonError> {
    let doc: Vec<char> = text.chars().collect();
    if doc.first() == Some(&'\u{feff}') {
        return Err(decode_error(
            "Unexpected UTF-8 BOM (decode using utf-8-sig)",
            &doc,
            0,
        ));
    }
    match decode(&doc, Surrogates::Raise) {
        Err(JsonError::LoneSurrogate) => {}
        other => return other,
    }
    if holds_mark(&decode(&doc, Surrogates::Mark)?) {
        return Err(JsonError::LoneSurrogate);
    }
    decode(&doc, Surrogates::Drop)
}

/// `json.loads(text)` where only a list or a dict is kept: `None` for any other value,
/// also a string that holds a lone surrogate.
///
/// # Errors
///
/// As [`loads`]; [`JsonError::LoneSurrogate`] only for a list or a dict that holds one.
pub fn loads_container(text: &str) -> Result<Option<Value>, JsonError> {
    match loads(text) {
        Ok(container @ (Value::List(_) | Value::Dict(_))) => Ok(Some(container)),
        Ok(_) => Ok(None),
        Err(JsonError::LoneSurrogate) => {
            let doc: Vec<char> = text.chars().collect();
            match decode(&doc, Surrogates::Mark)? {
                Value::List(_) | Value::Dict(_) => Err(JsonError::LoneSurrogate),
                _ => Ok(None),
            }
        }
        Err(error) => Err(error),
    }
}

/// `JSONDecoder.decode(s)`: one value between white space.
fn decode(doc: &[char], surrogates: Surrogates) -> Result<Value, JsonError> {
    let mut scanner = Scanner {
        s: doc,
        depth: 0,
        surrogates,
    };
    let start = skip_ws(doc, 0);
    let (value, end) = match scanner.scan_once(start) {
        Ok(found) => found,
        Err(Stop::Iteration(pos)) => return Err(decode_error("Expecting value", doc, pos)),
        Err(Stop::Raised(error)) => return Err(error),
    };
    let end = skip_ws(doc, end);
    if end != doc.len() {
        return Err(decode_error("Extra data", doc, end));
    }
    Ok(value)
}

/// What `scanstring` does with a lone surrogate, which a Rust string cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surrogates {
    /// Raise [`JsonError::LoneSurrogate`] at once.
    Raise,
    /// Write [`MARK`] and the private-use character `U+E000 + (code - 0xD800)`, and every
    /// `U+FFFF` of the text as two: distinct strings stay distinct, so duplicate keys merge
    /// as in Python, and a mark followed by no second `U+FFFF` is a lone surrogate.
    Mark,
    /// Leave it out: only where no lone surrogate is left in the result.
    Drop,
}

/// The mark of [`Surrogates::Mark`], a noncharacter.
const MARK: char = '\u{ffff}';

/// Whether a key or a string in `value` holds a lone surrogate as [`Surrogates::Mark`]
/// writes it. Walks with its own stack.
fn holds_mark(value: &Value) -> bool {
    let marked = |text: &str| {
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == MARK && chars.next() != Some(MARK) {
                return true;
            }
        }
        false
    };
    let mut stack = vec![value];
    while let Some(item) = stack.pop() {
        match item {
            Value::Str(text) if marked(text) => return true,
            Value::List(items) => stack.extend(items.iter()),
            Value::Dict(dict) => {
                for (key, value) in dict.iter() {
                    stack.push(key);
                    stack.push(value);
                }
            }
            _ => {}
        }
    }
    false
}

/// `WHITESPACE.match(s, idx).end()` of `decoder.py`: `[ \t\n\r]*`.
fn skip_ws(s: &[char], mut idx: usize) -> usize {
    while idx < s.len() && is_ws(s[idx]) {
        idx += 1;
    }
    idx
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

struct Scanner<'a> {
    s: &'a [char],
    depth: usize,
    surrogates: Surrogates,
}

/// An array or an object that `scan_once` is inside of, waiting for its next value.
enum Frame {
    /// `_parse_array_unicode`: the items so far.
    Array(Vec<Value>),
    /// `_parse_object_unicode`: the pairs so far and the key of the value being read.
    Object(Dict, String),
}

const IN_OBJECT: &str = " while decoding a JSON object from a unicode string";
const IN_ARRAY: &str = " while decoding a JSON array from a unicode string";

impl Scanner<'_> {
    fn starts_with(&self, idx: usize, word: &str) -> bool {
        let n = word.chars().count();
        idx + n <= self.s.len() && self.s[idx..idx + n].iter().copied().eq(word.chars())
    }

    fn at(&self, idx: usize, c: char) -> bool {
        idx < self.s.len() && self.s[idx] == c
    }

    /// `scan_once_unicode` with `_parse_object_unicode` and `_parse_array_unicode`. The C
    /// scanner recurses into each array and object; this walks the same steps in the same
    /// order with a stack of its own, so that the depth is bounded by [`MAX_DEPTH`] and
    /// not by the stack of the calling thread.
    fn scan_once(&mut self, start: usize) -> Result<(Value, usize), Stop> {
        let s = self.s;
        let mut stack: Vec<Frame> = Vec::new();
        let mut idx = start;
        loop {
            // A value starts at `idx`.
            let (mut value, mut next) = match s.get(idx) {
                None => return Err(Stop::Iteration(idx)),
                Some('"') => {
                    let (text, end) = scanstring(s, idx + 1, self.surrogates)?;
                    (Value::Str(text), end)
                }
                Some('{') => {
                    self.enter(IN_OBJECT)?;
                    idx = skip_ws(s, idx + 1);
                    if self.at(idx, '}') {
                        self.depth -= 1;
                        (Value::Dict(Dict::new()), idx + 1)
                    } else {
                        let (key, value_start) = self.property(idx)?;
                        stack.push(Frame::Object(Dict::new(), key));
                        idx = value_start;
                        continue;
                    }
                }
                Some('[') => {
                    self.enter(IN_ARRAY)?;
                    idx = skip_ws(s, idx + 1);
                    if self.at(idx, ']') {
                        self.depth -= 1;
                        (Value::List(Vec::new()), idx + 1)
                    } else {
                        stack.push(Frame::Array(Vec::new()));
                        continue;
                    }
                }
                Some('n') if self.starts_with(idx, "null") => (Value::None, idx + 4),
                Some('t') if self.starts_with(idx, "true") => (Value::Bool(true), idx + 4),
                Some('f') if self.starts_with(idx, "false") => (Value::Bool(false), idx + 5),
                Some('N') if self.starts_with(idx, "NaN") => (Value::Float(f64::NAN), idx + 3),
                Some('I') if self.starts_with(idx, "Infinity") => {
                    (Value::Float(f64::INFINITY), idx + 8)
                }
                Some('-') if self.starts_with(idx, "-Infinity") => {
                    (Value::Float(f64::NEG_INFINITY), idx + 9)
                }
                Some(_) => match_number(s, idx)?,
            };
            // The value is complete: hand it to the array or object it is in.
            loop {
                let Some(frame) = stack.last_mut() else {
                    return Ok((value, next));
                };
                idx = skip_ws(s, next);
                let (close, trailing) = match frame {
                    Frame::Array(items) => {
                        items.push(value);
                        (']', "Illegal trailing comma before end of array")
                    }
                    Frame::Object(dict, key) => {
                        dict.insert(Value::Str(std::mem::take(key)), value);
                        ('}', "Illegal trailing comma before end of object")
                    }
                };
                if self.at(idx, close) {
                    self.depth -= 1;
                    value = match stack.pop() {
                        Some(Frame::Array(items)) => Value::List(items),
                        Some(Frame::Object(dict, _)) => Value::Dict(dict),
                        None => Value::None,
                    };
                    next = idx + 1;
                    continue;
                }
                if !self.at(idx, ',') {
                    return Err(decode_error("Expecting ',' delimiter", s, idx).into());
                }
                let comma = idx;
                idx = skip_ws(s, idx + 1);
                if self.at(idx, close) {
                    return Err(decode_error(trailing, s, comma).into());
                }
                if let Some(Frame::Object(_, key)) = stack.last_mut() {
                    let (name, value_start) = self.property(idx)?;
                    *key = name;
                    idx = value_start;
                }
                break;
            }
        }
    }

    /// The key of an object at `idx` up to its value: `"key"`, white space, `:`, white
    /// space. Returns the key and where its value starts.
    fn property(&self, idx: usize) -> Result<(String, usize), Stop> {
        let s = self.s;
        if !self.at(idx, '"') {
            return Err(
                decode_error("Expecting property name enclosed in double quotes", s, idx).into(),
            );
        }
        let (key, next) = scanstring(s, idx + 1, self.surrogates)?;
        let colon = skip_ws(s, next);
        if !self.at(colon, ':') {
            return Err(decode_error("Expecting ':' delimiter", s, colon).into());
        }
        Ok((key, skip_ws(s, colon + 1)))
    }

    /// `Py_EnterRecursiveCall(where)`.
    fn enter(&mut self, place: &str) -> Result<(), Stop> {
        if self.depth >= MAX_DEPTH {
            return Err(Stop::Raised(JsonError::Recursion(format!(
                "maximum recursion depth exceeded{place}"
            ))));
        }
        self.depth += 1;
        Ok(())
    }
}

/// `_match_number_unicode`: an int or a float, `StopIteration(start)` if none starts here.
fn match_number(s: &[char], start: usize) -> Result<(Value, usize), Stop> {
    let end_idx = s.len();
    let digit = |i: usize| i < end_idx && s[i].is_ascii_digit();
    let mut idx = start;
    if s[idx] == '-' {
        idx += 1;
        if idx >= end_idx {
            return Err(Stop::Iteration(start));
        }
    }
    if ('1'..='9').contains(&s[idx]) {
        idx += 1;
        while digit(idx) {
            idx += 1;
        }
    } else if s[idx] == '0' {
        idx += 1;
    } else {
        return Err(Stop::Iteration(start));
    }
    let mut is_float = false;
    if idx + 1 < end_idx && s[idx] == '.' && s[idx + 1].is_ascii_digit() {
        is_float = true;
        idx += 2;
        while digit(idx) {
            idx += 1;
        }
    }
    if idx + 1 < end_idx && (s[idx] == 'e' || s[idx] == 'E') {
        let e_start = idx;
        idx += 1;
        if idx + 1 < end_idx && (s[idx] == '-' || s[idx] == '+') {
            idx += 1;
        }
        while digit(idx) {
            idx += 1;
        }
        if s[idx - 1].is_ascii_digit() {
            is_float = true;
        } else {
            idx = e_start;
        }
    }
    let text: String = s[start..idx].iter().collect();
    if is_float {
        // `float(text)`: correctly rounded, as Rust's parser of the same grammar.
        let value = text.parse::<f64>().unwrap_or(f64::NAN);
        return Ok((Value::Float(value), idx));
    }
    let digits = text.trim_start_matches('-').len();
    if digits > MAX_STR_DIGITS {
        return Err(Stop::Raised(JsonError::IntDigits(format!(
            "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion: \
             value has {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
        ))));
    }
    let int = match text.parse::<i64>() {
        Ok(small) => Int::from(small),
        Err(_) => Int::from_big(text.parse::<BigInt>().unwrap_or_default()),
    };
    Ok((Value::Int(int), idx))
}

/// `scanstring_unicode(pystr, end, strict=True)`: `end` is just after the opening quote.
/// A lone surrogate as `surrogates` says.
fn scanstring(s: &[char], mut end: usize, surrogates: Surrogates) -> Result<(String, usize), Stop> {
    let len = s.len();
    let begin = end - 1;
    let mut out = String::new();
    let push = |out: &mut String, c: char| {
        out.push(c);
        if c == MARK && surrogates == Surrogates::Mark {
            out.push(MARK);
        }
    };
    loop {
        let mut c = '\0';
        let mut next = end;
        while next < len {
            c = s[next];
            if c == '"' || c == '\\' {
                break;
            }
            if u32::from(c) <= 0x1f {
                return Err(decode_error("Invalid control character at", s, next).into());
            }
            next += 1;
        }
        if !(c == '"' || c == '\\') || next >= len {
            return Err(decode_error("Unterminated string starting at", s, begin).into());
        }
        for &c in &s[end..next] {
            push(&mut out, c);
        }
        next += 1;
        if c == '"' {
            end = next;
            break;
        }
        if next == len {
            return Err(decode_error("Unterminated string starting at", s, begin).into());
        }
        let escape = s[next];
        if escape != 'u' {
            end = next + 1;
            let decoded = match escape {
                '"' => '"',
                '\\' => '\\',
                '/' => '/',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                _ => {
                    return Err(decode_error("Invalid \\escape", s, end - 2).into());
                }
            };
            push(&mut out, decoded);
            continue;
        }
        next += 1;
        end = next + 4;
        if end >= len {
            return Err(decode_error("Invalid \\uXXXX escape", s, next - 1).into());
        }
        let mut code =
            hex4(s, next).ok_or_else(|| decode_error("Invalid \\uXXXX escape", s, end - 5))?;
        next = end;
        if (0xD800..=0xDBFF).contains(&code)
            && end + 6 < len
            && s[next] == '\\'
            && s[next + 1] == 'u'
        {
            let low_start = next + 2;
            let low = hex4(s, low_start)
                .ok_or_else(|| decode_error("Invalid \\uXXXX escape", s, end + 6 - 5))?;
            if (0xDC00..=0xDFFF).contains(&low) {
                code = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                end += 6;
            }
        }
        match (char::from_u32(code), surrogates) {
            (Some(ch), _) => push(&mut out, ch),
            (None, Surrogates::Raise) => return Err(Stop::Raised(JsonError::LoneSurrogate)),
            (None, Surrogates::Mark) => {
                out.push(MARK);
                out.extend(char::from_u32(0xE000 + (code - 0xD800)));
            }
            (None, Surrogates::Drop) => {}
        }
    }
    Ok((out, end))
}

/// Four hex digits from `start`, `None` if one is not a hex digit.
fn hex4(s: &[char], start: usize) -> Option<u32> {
    let mut code = 0u32;
    for &c in &s[start..start + 4] {
        code = (code << 4) | c.to_digit(16)?;
    }
    Some(code)
}
