//! JSON text in and out.
//!
//! [`parse`] reads JSON text as pydantic's reader jiter does for `model_validate_json`:
//! duplicate keys kept in order, ints of any size (up to 4300 digits), `NaN`, `Infinity` and
//! `-Infinity` accepted, a recursion limit of 200, and jiter's error messages with their
//! line and column. jiter's source is not part of the pydantic-core sdist: the messages and
//! positions here are those the golden case `pydantic/features/json/validate` records.
//!
//! [`write_json`] writes JSON as pydantic-core's serializer does with serde_json: compact or
//! indented by `PrettyFormatter`, floats in the shortest form that reads back (serde_json's
//! own), strings escaped as serde_json does.

use num_bigint::BigInt;

use crate::value::Int;

/// A JSON value as jiter reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An int.
    Int(Int),
    /// A float, also `NaN` and the infinities.
    Float(f64),
    /// A string.
    Str(String),
    /// An array.
    Array(Vec<JsonValue>),
    /// An object: every key in order, duplicates included.
    Object(Vec<(String, JsonValue)>),
}

/// The deepest nesting of arrays and objects jiter reads.
const RECURSION_LIMIT: usize = 200;

/// The most digits of an int jiter reads (Python's `int_max_str_digits`).
const MAX_INT_DIGITS: usize = 4300;

/// A JSON error: jiter's message and the byte index it refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// The message without the position (`EOF while parsing a value`).
    pub message: &'static str,
    /// The byte index of the error.
    pub index: usize,
}

impl JsonError {
    /// Returns the message with the line and column, as jiter's `description` gives it.
    #[must_use]
    pub fn description(&self, data: &str) -> String {
        let bytes = data.as_bytes();
        let mut line = 1;
        let mut line_start = 0;
        let mut index = 0;
        while let Some(&byte) = bytes.get(index) {
            if byte == b'\n' {
                line += 1;
                line_start = index + 1;
            }
            if index == self.index {
                return format!(
                    "{} at line {line} column {}",
                    self.message,
                    index + 1 - line_start
                );
            }
            index += 1;
        }
        format!(
            "{} at line {line} column {}",
            self.message,
            index.saturating_sub(line_start)
        )
    }
}

/// Reads a JSON text.
///
/// # Errors
///
/// A [`JsonError`] where jiter raises one.
pub fn parse(data: &str) -> Result<JsonValue, JsonError> {
    let mut parser = Parser {
        data: data.as_bytes(),
        index: 0,
    };
    let value = parser.value(0, "EOF while parsing a value")?;
    parser.skip_whitespace();
    if parser.index < parser.data.len() {
        return Err(parser.error("trailing characters", parser.index));
    }
    Ok(value)
}

struct Parser<'a> {
    data: &'a [u8],
    index: usize,
}

impl Parser<'_> {
    fn error(&self, message: &'static str, index: usize) -> JsonError {
        JsonError { message, index }
    }

    fn skip_whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.data.get(self.index) {
            self.index += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_whitespace();
        self.data.get(self.index).copied()
    }

    fn value(&mut self, depth: usize, eof: &'static str) -> Result<JsonValue, JsonError> {
        let Some(byte) = self.peek() else {
            return Err(self.error(eof, self.index));
        };
        match byte {
            b'n' => self.ident(b"null", JsonValue::Null),
            b't' => self.ident(b"true", JsonValue::Bool(true)),
            b'f' => self.ident(b"false", JsonValue::Bool(false)),
            b'N' => self.ident(b"NaN", JsonValue::Float(f64::NAN)),
            b'I' => self.ident(b"Infinity", JsonValue::Float(f64::INFINITY)),
            b'"' => self.string().map(JsonValue::Str),
            b'[' => {
                if depth >= RECURSION_LIMIT {
                    return Err(self.error("recursion limit exceeded", self.index + 1));
                }
                self.index += 1;
                self.array(depth + 1)
            }
            b'{' => {
                if depth >= RECURSION_LIMIT {
                    return Err(self.error("recursion limit exceeded", self.index + 1));
                }
                self.index += 1;
                self.object(depth + 1)
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(self.error("expected value", self.index)),
        }
    }

    /// Reads a literal word; the error points at the first byte that differs.
    fn ident(&mut self, word: &[u8], value: JsonValue) -> Result<JsonValue, JsonError> {
        for (offset, &expected) in word.iter().enumerate() {
            match self.data.get(self.index + offset) {
                Some(&byte) if byte == expected => {}
                Some(_) => return Err(self.error("expected ident", self.index + offset)),
                None => {
                    return Err(self.error("EOF while parsing a value", self.data.len()));
                }
            }
        }
        self.index += word.len();
        Ok(value)
    }

    fn array(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        let mut items = Vec::new();
        match self.peek() {
            None => return Err(self.error("EOF while parsing a list", self.index)),
            Some(b']') => {
                self.index += 1;
                return Ok(JsonValue::Array(items));
            }
            Some(_) => {}
        }
        let mut eof = "EOF while parsing a list";
        loop {
            items.push(self.value(depth, eof)?);
            eof = "EOF while parsing a value";
            match self.peek() {
                None => return Err(self.error("EOF while parsing a list", self.index)),
                Some(b',') => {
                    self.index += 1;
                    if self.peek() == Some(b']') {
                        return Err(self.error("trailing comma", self.index));
                    }
                }
                Some(b']') => {
                    self.index += 1;
                    return Ok(JsonValue::Array(items));
                }
                Some(_) => return Err(self.error("expected `,` or `]`", self.index)),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        let mut pairs = Vec::new();
        match self.peek() {
            None => return Err(self.error("EOF while parsing an object", self.index)),
            Some(b'}') => {
                self.index += 1;
                return Ok(JsonValue::Object(pairs));
            }
            Some(_) => {}
        }
        let mut eof = "EOF while parsing an object";
        loop {
            match self.peek() {
                None => return Err(self.error(eof, self.index)),
                Some(b'"') => {}
                Some(_) => return Err(self.error("key must be a string", self.index)),
            }
            let key = self.string()?;
            match self.peek() {
                None => return Err(self.error("EOF while parsing an object", self.index)),
                Some(b':') => self.index += 1,
                Some(_) => return Err(self.error("expected `:`", self.index)),
            }
            let value = self.value(depth, "EOF while parsing a value")?;
            pairs.push((key, value));
            eof = "EOF while parsing a value";
            match self.peek() {
                None => return Err(self.error("EOF while parsing an object", self.index)),
                Some(b',') => {
                    self.index += 1;
                    if self.peek() == Some(b'}') {
                        return Err(self.error("trailing comma", self.index));
                    }
                }
                Some(b'}') => {
                    self.index += 1;
                    return Ok(JsonValue::Object(pairs));
                }
                Some(_) => return Err(self.error("expected `,` or `}`", self.index)),
            }
        }
    }

    /// Reads a string; `self.index` is at the opening quote.
    fn string(&mut self) -> Result<String, JsonError> {
        self.index += 1;
        let mut text: Vec<u8> = Vec::new();
        loop {
            let Some(&byte) = self.data.get(self.index) else {
                return Err(self.error("EOF while parsing a string", self.data.len()));
            };
            match byte {
                b'"' => {
                    self.index += 1;
                    // The input is a `str`, and escapes only add whole characters.
                    return Ok(String::from_utf8(text).unwrap_or_default());
                }
                b'\\' => {
                    let escape_index = self.index + 1;
                    let Some(&escape) = self.data.get(escape_index) else {
                        return Err(self.error("EOF while parsing a string", self.data.len()));
                    };
                    self.index += 2;
                    let simple = match escape {
                        b'"' => Some(b'"'),
                        b'\\' => Some(b'\\'),
                        b'/' => Some(b'/'),
                        b'b' => Some(0x08),
                        b'f' => Some(0x0c),
                        b'n' => Some(b'\n'),
                        b'r' => Some(b'\r'),
                        b't' => Some(b'\t'),
                        b'u' => None,
                        _ => return Err(self.error("invalid escape", escape_index)),
                    };
                    if let Some(simple) = simple {
                        text.push(simple);
                        continue;
                    }
                    let code = self.hex4()?;
                    let scalar = if (0xD800..0xDC00).contains(&code) {
                        // A leading surrogate needs `\u` and a trailing one.
                        match (self.data.get(self.index), self.data.get(self.index + 1)) {
                            (Some(b'\\'), Some(b'u')) => {
                                self.index += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err(self.error(
                                        "lone leading surrogate in hex escape",
                                        self.index - 1,
                                    ));
                                }
                                0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00)
                            }
                            (None, _) | (Some(b'\\'), None) => {
                                return Err(
                                    self.error("EOF while parsing a string", self.data.len())
                                );
                            }
                            // `parse_escape`: another escape after the leading surrogate
                            // fails one byte further on, past its backslash.
                            (Some(b'\\'), Some(_)) => {
                                return Err(
                                    self.error("unexpected end of hex escape", self.index + 1)
                                );
                            }
                            _ => {
                                return Err(self.error("unexpected end of hex escape", self.index));
                            }
                        }
                    } else if (0xDC00..0xE000).contains(&code) {
                        return Err(
                            self.error("lone leading surrogate in hex escape", self.index - 1)
                        );
                    } else {
                        code
                    };
                    let character = char::from_u32(scalar).unwrap_or('\u{fffd}');
                    let mut buffer = [0u8; 4];
                    text.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                }
                0x00..=0x1f => {
                    return Err(self.error(
                        "control character (\\u0000-\\u001F) found while parsing a string",
                        self.index,
                    ));
                }
                _ => {
                    text.push(byte);
                    self.index += 1;
                }
            }
        }
    }

    /// Reads the four hex digits of a `\u` escape.
    fn hex4(&mut self) -> Result<u32, JsonError> {
        let mut code = 0;
        for _ in 0..4 {
            let Some(&byte) = self.data.get(self.index) else {
                return Err(self.error("EOF while parsing a string", self.data.len()));
            };
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(self.error("invalid escape", self.index)),
            };
            code = code * 16 + u32::from(digit);
            self.index += 1;
        }
        Ok(code)
    }

    /// Reads a number; `self.index` is at its first byte.
    fn number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.index;
        let mut index = start;
        if self.data.get(index) == Some(&b'-') {
            index += 1;
            if self.data.get(index) == Some(&b'I') {
                self.index = index;
                return match self.ident(b"Infinity", JsonValue::Null) {
                    Ok(_) => Ok(JsonValue::Float(f64::NEG_INFINITY)),
                    Err(error) => Err(error),
                };
            }
        }
        let digits_start = index;
        match self.data.get(index) {
            Some(b'0') => {
                index += 1;
                if let Some(b'0'..=b'9') = self.data.get(index) {
                    return Err(self.error("invalid number", index));
                }
            }
            Some(b'1'..=b'9') => {
                while let Some(b'0'..=b'9') = self.data.get(index) {
                    index += 1;
                }
                // jiter bounds the scan of the integer part, float or int: one digit past the
                // limit is out of range, at that digit.
                if index - digits_start > MAX_INT_DIGITS {
                    return Err(
                        self.error("number out of range", digits_start + MAX_INT_DIGITS + 1)
                    );
                }
            }
            Some(_) => return Err(self.error("invalid number", index)),
            None => return Err(self.error("EOF while parsing a value", index)),
        }
        let mut is_float = false;
        if self.data.get(index) == Some(&b'.') {
            is_float = true;
            index += 1;
            match self.data.get(index) {
                Some(b'0'..=b'9') => {}
                Some(_) => return Err(self.error("invalid number", index)),
                None => return Err(self.error("EOF while parsing a value", index)),
            }
            while let Some(b'0'..=b'9') = self.data.get(index) {
                index += 1;
            }
        }
        if let Some(b'e' | b'E') = self.data.get(index) {
            is_float = true;
            index += 1;
            if let Some(b'+' | b'-') = self.data.get(index) {
                index += 1;
            }
            match self.data.get(index) {
                Some(b'0'..=b'9') => {}
                Some(_) => return Err(self.error("invalid number", index)),
                None => return Err(self.error("EOF while parsing a value", index)),
            }
            while let Some(b'0'..=b'9') = self.data.get(index) {
                index += 1;
            }
        }
        self.index = index;
        let text = std::str::from_utf8(&self.data[start..index]).unwrap_or("0");
        if is_float {
            return Ok(JsonValue::Float(text.parse::<f64>().unwrap_or(f64::NAN)));
        }
        match text.parse::<i64>() {
            Ok(small) => Ok(JsonValue::Int(Int::Small(small))),
            Err(_) => Ok(JsonValue::Int(Int::from_big(
                text.parse::<BigInt>().unwrap_or_default(),
            ))),
        }
    }
}

/// Parses a whole string as a JSON int, as jiter's `NumberInt::try_from` does for
/// pydantic-core's `str_as_int`.
///
/// # Errors
///
/// `Err(true)` for an int of too many digits (`NumberOutOfRange`), `Err(false)` for
/// anything that is not exactly one JSON int.
pub fn number_int(text: &str) -> Result<Int, bool> {
    let bytes = text.as_bytes();
    let mut index = usize::from(bytes.first() == Some(&b'-'));
    let digits_start = index;
    match bytes.get(index) {
        Some(b'0') => index += 1,
        Some(b'1'..=b'9') => {
            while let Some(b'0'..=b'9') = bytes.get(index) {
                index += 1;
            }
        }
        _ => return Err(false),
    }
    if index - digits_start > MAX_INT_DIGITS {
        return Err(true);
    }
    if index != bytes.len() {
        return Err(false);
    }
    match text.parse::<i64>() {
        Ok(small) => Ok(Int::Small(small)),
        Err(_) => text.parse::<BigInt>().map(Int::from_big).map_err(|_| false),
    }
}

// --------------------------------------------------------------------------------------
// Writing
// --------------------------------------------------------------------------------------

/// A JSON value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonOut {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An int of any size.
    Int(Int),
    /// A float.
    Float(f64),
    /// A string.
    Str(String),
    /// An array.
    Array(Vec<JsonOut>),
    /// An object, keys in order.
    Object(Vec<(String, JsonOut)>),
}

/// How NaN and the infinities are written (`ser_json_inf_nan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NanMode {
    /// As `null` (the default of `model_dump_json`).
    Null,
    /// As `NaN`, `Infinity` and `-Infinity` (`ValidationError.json()`).
    Constants,
}

/// Writes a JSON value, compact or indented by `indent` spaces.
#[must_use]
pub fn write_json(value: &JsonOut, indent: Option<usize>, nan: NanMode) -> String {
    let mut out = String::new();
    write_value(&mut out, value, indent, 0, nan);
    out
}

fn newline(out: &mut String, indent: usize, level: usize) {
    out.push('\n');
    for _ in 0..indent * level {
        out.push(' ');
    }
}

fn write_value(
    out: &mut String,
    value: &JsonOut,
    indent: Option<usize>,
    level: usize,
    nan: NanMode,
) {
    match value {
        JsonOut::Null => out.push_str("null"),
        JsonOut::Bool(true) => out.push_str("true"),
        JsonOut::Bool(false) => out.push_str("false"),
        JsonOut::Int(int) => out.push_str(&int.to_string()),
        JsonOut::Float(float) => out.push_str(&float_json(*float, nan)),
        JsonOut::Str(text) => out.push_str(&string_json(text)),
        JsonOut::Array(items) => {
            out.push('[');
            if items.is_empty() {
                out.push(']');
                return;
            }
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                if let Some(indent) = indent {
                    newline(out, indent, level + 1);
                }
                write_value(out, item, indent, level + 1, nan);
            }
            if let Some(indent) = indent {
                newline(out, indent, level);
            }
            out.push(']');
        }
        JsonOut::Object(pairs) => {
            out.push('{');
            if pairs.is_empty() {
                out.push('}');
                return;
            }
            for (position, (key, item)) in pairs.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                if let Some(indent) = indent {
                    newline(out, indent, level + 1);
                }
                out.push_str(&string_json(key));
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write_value(out, item, indent, level + 1, nan);
            }
            if let Some(indent) = indent {
                newline(out, indent, level);
            }
            out.push('}');
        }
    }
}

/// Returns a float as serde_json writes it, NaN and the infinities by `nan`.
#[must_use]
pub fn float_json(float: f64, nan: NanMode) -> String {
    if float.is_finite() {
        return serde_json::to_string(&float).unwrap_or_default();
    }
    match nan {
        NanMode::Null => "null".to_owned(),
        NanMode::Constants if float.is_nan() => "NaN".to_owned(),
        NanMode::Constants if float > 0.0 => "Infinity".to_owned(),
        NanMode::Constants => "-Infinity".to_owned(),
    }
}

/// Returns a string as serde_json writes it.
#[must_use]
pub fn string_json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}
